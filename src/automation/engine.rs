use crate::api::{TorboxClient, ApiError};
use crate::api::types::{Torrent, UsenetDownload};
use crate::automation::types::*;
use chrono::{DateTime, Utc};
use leptos::logging::log;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::time::{timeout_at, Duration, Instant};

pub struct AutomationEngine;

impl AutomationEngine {
    pub fn new() -> Self {
        Self
    }

    pub async fn execute_rule(
        &self,
        rule: &AutomationRule,
        api_key: &str,
        timeout: Duration,
    ) -> Result<ExecutionResult, String> {
        self.execute_with_client(rule, &TorboxClient::new(api_key.to_owned()), timeout).await
    }

    async fn execute_with_client(
        &self,
        rule: &AutomationRule,
        client: &TorboxClient,
        timeout: Duration,
    ) -> Result<ExecutionResult, String> {
        if rule.conditions.is_empty() {
            return Err("At least one condition is required".to_owned());
        }

        let deadline = Instant::now().checked_add(timeout)
            .ok_or("Rule execution timeout is too large")?;
        let matches = timeout_at(deadline, self.matching_items(rule, client))
            .await.map_err(|_| "Rule timed out while loading downloads".to_owned())??;
        let total_items = matches.len() as i32;
        let action = &rule.action_config.action_type;
        let (operation, action_name) = match action {
            ActionType::StopSeeding => ("stop_seeding", "Stop Seeding"),
            ActionType::Delete => ("delete", "Delete"),
            ActionType::Stop => ("stop", "Stop"),
            ActionType::Resume => ("resume", "Resume"),
            ActionType::Restart => ("restart", "Restart"),
            ActionType::Reannounce => ("reannounce", "Reannounce"),
            ActionType::ForceStart => ("start", "Force Start"),
            ActionType::DeleteUsenet => ("delete", "Delete Usenet Download"),
        };
        let mut processed_items = Vec::new();

        for (id, name) in matches {
            if Instant::now() >= deadline {
                break;
            }
            let request = || async {
                if matches!(action, ActionType::DeleteUsenet) {
                    client.control_usenet_download(operation.to_owned(), id, false).await
                } else {
                    client.control_torrent(operation.to_owned(), id, false).await
                }
            };
            let mut result = timeout_at(deadline.min(Instant::now() + Duration::from_secs(10)), request()).await;
            if matches!(&result, Ok(Err(error)) if is_rate_limited(error))
                && deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(2)
            {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if Instant::now() < deadline {
                    result = timeout_at(deadline.min(Instant::now() + Duration::from_secs(10)), request()).await;
                }
            }

            let error = match result {
                Ok(Ok(_)) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(_) => Some("Action timed out. The upstream result is unknown.".to_owned()),
            };
            processed_items.push(ProcessedItem {
                id,
                name,
                action: action_name.to_owned(),
                success: error.is_none(),
                error,
            });
        }

        let items_processed = processed_items.len() as i32;
        let partial = items_processed < total_items;
        let failures = processed_items.iter().filter_map(|item| item.error.as_deref()).collect::<Vec<_>>();
        let mut issues = Vec::new();
        if partial {
            issues.push(format!("Rule timed out after attempting {items_processed} of {total_items} matching items"));
        }
        if !failures.is_empty() {
            issues.push(format!(
                "{} of {items_processed} actions failed: {}",
                failures.len(),
                failures.iter().take(3).copied().collect::<Vec<_>>().join("; "),
            ));
        }
        Ok(ExecutionResult {
            items_processed,
            total_items,
            success: issues.is_empty(),
            error_message: (!issues.is_empty()).then(|| issues.join(". ")),
            processed_items: Some(processed_items),
            partial,
        })
    }

    async fn matching_items(
        &self,
        rule: &AutomationRule,
        client: &TorboxClient,
    ) -> Result<Vec<(i32, String)>, String> {
        if matches!(rule.action_config.action_type, ActionType::DeleteUsenet) {
            if rule.conditions.iter().any(|condition| !condition.r#type.supports_usenet()) {
                return Err("This rule uses a condition unsupported for Usenet downloads".to_owned());
            }
            let mut matches = Vec::new();
            let page_size = 1000;
            let mut offset = 0;
            let mut seen = std::collections::HashSet::new();
            loop {
                let response = client.get_usenet_download_list(None, Some(true), Some(offset), Some(page_size))
                    .await.map_err(|error| format!("Failed to fetch Usenet downloads: {error}"))?;
                let page = response.data.ok_or("No Usenet data returned")?;
                let count = page.len() as i32;
                let seen_before = seen.len();
                matches.extend(page.into_iter().filter(|item| {
                    seen.insert(item.id) && rule.conditions.iter().all(|condition| evaluate_usenet(condition, item))
                }).map(|item| (item.id, item.name)));
                if count < page_size {
                    return Ok(matches);
                }
                if seen_before == seen.len() {
                    return Err("Usenet listing returned the same page twice".to_owned());
                }
                offset = offset.checked_add(count).ok_or("Usenet list offset overflow")?;
            }
        }

        let mut matches = Vec::new();
        let page_size = 1000;
        let mut offset = 0;
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = self.fetch_torrents_with_retry(client, &rule.name, offset, page_size).await?;
            let count = page.len() as i32;
            let seen_before = seen.len();
            matches.extend(page.into_iter().filter(|item| {
                seen.insert(item.id) && rule.conditions.iter().all(|condition| self.evaluate_condition(condition, item))
            }).map(|item| (item.id, item.name)));
            if count < page_size {
                return Ok(matches);
            }
            if seen_before == seen.len() {
                return Err("Torrent listing returned the same page twice".to_owned());
            }
            offset = offset.checked_add(count).ok_or("Torrent list offset overflow")?;
        }
    }

    fn evaluate_condition(&self, condition: &Condition, item: &Torrent) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        let condition_value: Option<f64> = match condition.r#type {
            ConditionType::SeedingTime => {
                if !item.active {
                    return false;
                }
                if !item.download_finished {
                    return false;
                }
                if let Some(cached_at) = &item.cached_at {
                    if let Ok(cached_time) = DateTime::parse_from_rfc3339(cached_at) {
                        let elapsed = now - cached_time.timestamp();
                        Some(elapsed as f64 / 3600.0)
                    } else {
                        return false;
                    }
                } else if let Ok(updated_time) = DateTime::parse_from_rfc3339(&item.updated_at) {
                    let elapsed = now - updated_time.timestamp();
                    Some(elapsed as f64 / 3600.0)
                } else {
                    return false;
                }
            }
            ConditionType::SeedingRatio => {
                if !item.active {
                    return false;
                }
                Some(item.ratio as f64)
            }
            ConditionType::StalledTime => {
                let status_lower = item.download_state.to_lowercase();
                
                if status_lower.contains("stalled") {
                    if let Ok(created_time) = DateTime::parse_from_rfc3339(&item.created_at) {
                        let elapsed = now - created_time.timestamp();
                        Some(elapsed as f64 / 3600.0)
                    } else {
                        Some(0.0)
                    }
                } else {
                    let is_downloading_status = status_lower == "downloading" 
                        || status_lower == "active" 
                        || status_lower.contains("downloading");
                    let is_checking = status_lower == "checking";
                    
                    if !is_downloading_status && !is_checking {
                        return false;
                    }
                    
                    let has_no_speed = item.download_speed < 1024;
                    let has_no_seeds = item.seeds == 0;
                    let has_no_peers = item.peers == 0;
                    let is_inactive = !item.active;
                    
                    let is_stalled = if is_checking {
                        if let Ok(updated_time) = DateTime::parse_from_rfc3339(&item.updated_at) {
                            let elapsed = now - updated_time.timestamp();
                            elapsed > 21600
                        } else {
                            false
                        }
                    } else if is_downloading_status {
                        has_no_speed && item.upload_speed == 0 && ((has_no_seeds && has_no_peers) || is_inactive)
                    } else {
                        false
                    };
                    
                    if !is_stalled {
                        return false;
                    }
                    
                    if let Ok(updated_time) = DateTime::parse_from_rfc3339(&item.updated_at) {
                        let elapsed = now - updated_time.timestamp();
                        Some(elapsed as f64 / 3600.0)
                    } else {
                        return false;
                    }
                }
            }
            ConditionType::Age => {
                if let Ok(created_time) = DateTime::parse_from_rfc3339(&item.created_at) {
                    let elapsed = now - created_time.timestamp();
                    Some(elapsed as f64 / 3600.0)
                } else {
                    return false;
                }
            }
            ConditionType::DownloadSpeed => Some(item.download_speed as f64),
            ConditionType::UploadSpeed => Some(item.upload_speed as f64),
            ConditionType::FileSize => Some(item.size as f64 / (1024.0 * 1024.0 * 1024.0)),
            ConditionType::Progress => Some(item.progress as f64),
            ConditionType::Seeds => Some(item.seeds as f64),
            ConditionType::Peers => Some(item.peers as f64),
            ConditionType::TotalUploaded => Some(item.total_uploaded as f64 / (1024.0 * 1024.0 * 1024.0)),
            ConditionType::TotalDownloaded => Some(item.total_downloaded as f64 / (1024.0 * 1024.0 * 1024.0)),
            ConditionType::DownloadState => {
                return match condition.value as i32 {
                    0 => item.download_state == "downloading",
                    1 => item.download_state == "uploading" || item.download_state == "uploading (no peers)",
                    2 => item.download_state == "stopped seeding" || item.download_state == "stopped",
                    3 => item.download_state == "cached",
                    _ => false,
                };
            }
            ConditionType::Inactive => {
                let status_lower = item.download_state.to_lowercase();
                
                if status_lower == "reported missing"
                    || status_lower == "missingfiles"
                    || status_lower == "failed"
                    || status_lower.starts_with("failed")
                    || status_lower == "error" {
                    Some(1.0)
                } else if item.download_finished {
                    Some(0.0)
                } else {
                    let is_stalled = {
                        let is_checking = status_lower == "checking";
                        let is_downloading_status = status_lower == "downloading" 
                            || status_lower == "active" 
                            || status_lower.contains("downloading");
                        
                        if is_checking {
                            if let Ok(updated_time) = DateTime::parse_from_rfc3339(&item.updated_at) {
                                let elapsed = now - updated_time.timestamp();
                                elapsed > 21600
                            } else {
                                false
                            }
                        } else if is_downloading_status {
                            let has_no_speed = item.download_speed < 1024;
                            let has_no_seeds = item.seeds == 0;
                            let has_no_peers = item.peers == 0;
                            let is_inactive = !item.active;
                            
                            has_no_speed && item.upload_speed == 0 && ((has_no_seeds && has_no_peers) || is_inactive)
                        } else {
                            status_lower.contains("stalled")
                        }
                    };
                    
                    if is_stalled && !item.active {
                        Some(1.0)
                    } else {
                        let is_expired = if let Some(expires_at) = &item.expires_at {
                            if let Ok(expires_time) = DateTime::parse_from_rfc3339(expires_at) {
                                expires_time.timestamp() < now
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        
                        if is_expired || status_lower == "expired" {
                            Some(1.0)
                        } else if !item.active 
                            && status_lower != "expired" 
                            && !status_lower.contains("cached") 
                            && !status_lower.contains("completed") 
                            && !status_lower.contains("uploading") 
                            && !status_lower.contains("seeding")
                            && !status_lower.contains("stalled") {
                            Some(1.0)
                        } else if status_lower == "stopped seeding" 
                            || status_lower == "stopped"
                            || status_lower == "error"
                            || status_lower == "failed" {
                            Some(1.0)
                        } else {
                            Some(0.0)
                        }
                    }
                }
            }
            ConditionType::DownloadFinished => {
                return if item.download_finished { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::Cached => {
                return if item.cached { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::Private => {
                return if item.private { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::LongTermSeeding => {
                return if item.long_term_seeding { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::SeedTorrent => {
                return if item.seed_torrent { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::ETA => {
                Some(item.eta as f64 / 3600.0)
            }
            ConditionType::Availability => {
                Some(item.availability as f64)
            }
            ConditionType::ExpiresAt => {
                if let Some(expires_at) = &item.expires_at {
                    if let Ok(expires_time) = DateTime::parse_from_rfc3339(expires_at) {
                        let elapsed = expires_time.timestamp() - now;
                        if elapsed > 0 {
                            Some(elapsed as f64 / 3600.0)
                        } else {
                            Some(0.0)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            ConditionType::DownloadPresent => {
                return if item.download_present { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::TorrentFile => {
                return if item.torrent_file { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::AllowZipped => {
                return if item.allow_zipped { 1.0 } else { 0.0 } == condition.value;
            }
            ConditionType::HasMagnet => {
                return if item.magnet.is_some() { 1.0 } else { 0.0 } == condition.value;
            }
        };

        let Some(condition_value) = condition_value else { return false };
        compare(condition, condition_value)
    }

    async fn fetch_torrents_with_retry(
        &self,
        client: &TorboxClient,
        rule_name: &str,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<Torrent>, String> {
        let max_retries = 3;
        let mut last_error = None;
        
        for attempt in 1..=max_retries {
            match client.get_torrent_list(None, Some(true), Some(offset), Some(limit)).await {
                Ok(response) => {
                    if let Some(data) = response.data {
                        if attempt > 1 {
                            log!("Successfully fetched torrent list for rule '{}' on attempt {}", rule_name, attempt);
                        }
                        return Ok(data);
                    } else {
                        return Err("No torrent data returned".to_string());
                    }
                }
                Err(e) => {
                    let error_str = e.to_string();
                    let is_transient = error_str.contains("530") 
                        || error_str.contains("504") 
                        || error_str.contains("502") 
                        || error_str.contains("503")
                        || error_str.contains("Network error");
                    
                    last_error = Some(error_str.clone());
                    
                    if is_transient && attempt < max_retries {
                        let delay_secs = attempt as u64;
                        log!("Transient error fetching torrents for rule '{}' (attempt {}/{}): {}. Retrying in {} seconds...", 
                             rule_name, attempt, max_retries, error_str, delay_secs);
                        tokio::time::sleep(tokio::time::Duration::from_secs(delay_secs)).await;
                        continue;
                    } else {
                        if !is_transient {
                            return Err(format!("Failed to fetch torrents: {}", error_str));
                        }
                    }
                }
            }
        }
        
        Err(format!("Failed to fetch torrents after {} attempts: {}", max_retries, last_error.unwrap_or_else(|| "Unknown error".to_string())))
    }
}

fn is_rate_limited(error: &ApiError) -> bool {
    matches!(error, ApiError::HttpError { status_code: 429, .. } | ApiError::RateLimitError)
}

fn evaluate_usenet(condition: &Condition, item: &UsenetDownload) -> bool {
    let now = Utc::now();
    let hours_since = |timestamp: &str| {
        DateTime::parse_from_rfc3339(timestamp).ok()
            .map(|time| (now.timestamp() - time.timestamp()) as f64 / 3600.0)
    };
    let hours_until = |timestamp: &str| hours_since(timestamp).map(|hours| -hours);
    let actual = match condition.r#type {
        ConditionType::Age => hours_since(&item.created_at),
        ConditionType::ExpiresAt => item.expires_at.as_deref().and_then(hours_until),
        ConditionType::DownloadSpeed => Some(item.download_speed as f64),
        ConditionType::FileSize => Some(item.size as f64 / 1024_f64.powi(3)),
        ConditionType::Progress => Some(item.progress as f64),
        ConditionType::ETA if item.eta >= 0 => Some(item.eta as f64 / 3600.0),
        ConditionType::Inactive => Some(f64::from(u8::from(!item.active && !item.download_finished))),
        ConditionType::DownloadFinished => Some(f64::from(u8::from(item.download_finished))),
        ConditionType::Cached => Some(f64::from(u8::from(item.cached))),
        ConditionType::DownloadPresent => Some(f64::from(u8::from(item.download_present))),
        _ => None,
    };
    actual.is_some_and(|actual| compare(condition, actual))
}

fn compare(condition: &Condition, actual: f64) -> bool {
    match condition.operator {
        Operator::GreaterThan => actual > condition.value,
        Operator::LessThan => actual < condition.value,
        Operator::GreaterThanOrEqual => actual >= condition.value,
        Operator::LessThanOrEqual => actual <= condition.value,
        Operator::Equal => (actual - condition.value).abs() < 0.001,
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionResult {
    pub items_processed: i32,
    pub total_items: i32,
    pub success: bool,
    pub error_message: Option<String>,
    pub processed_items: Option<Vec<ProcessedItem>>,
    pub partial: bool,
}

impl Default for AutomationEngine {
    fn default() -> Self {
        Self::new()
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, routing::{get, post}, Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    fn usenet(id: i32, created_at: &str, active: bool) -> Value {
        json!({
            "id": id, "auth_id": "fixture", "hash": "", "name": format!("NZB {id}"),
            "download_id": "fixture", "size": 10, "active": active, "created_at": created_at,
            "updated_at": created_at, "download_state": "failed", "download_speed": 0,
            "eta": -1, "progress": 0, "download_present": false, "download_finished": false,
            "cached": false, "files": [],
        })
    }

    #[tokio::test]
    async fn usenet_rule_deletes_only_items_matching_every_condition() {
        let actions = Arc::new(Mutex::new(Vec::<Value>::new()));
        let app = Router::new()
            .route("/v1/api/usenet/mylist", get(|| async {
                Json(json!({"success": true, "detail": "fixture", "data": [
                    usenet(1, "2020-01-01T00:00:00Z", false),
                    usenet(2, "2020-01-01T00:00:00Z", true),
                    usenet(3, &Utc::now().to_rfc3339(), false),
                    usenet(4, "invalid", false),
                ]}))
            }))
            .route("/v1/api/usenet/controlusenetdownload", post(
                |State(actions): State<Arc<Mutex<Vec<Value>>>>, Json(payload): Json<Value>| async move {
                    actions.lock().unwrap().push(payload);
                    Json(json!({"success": true, "detail": "fixture", "data": null}))
                }
            ))
            .with_state(actions.clone());

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = crate::api::types::ApiConfig {
            main_api_base: format!("http://{address}"),
            api_key: "fixture".to_owned(),
            ..crate::api::types::ApiConfig::default()
        };
        let client = TorboxClient::with_config(config);
        let mut rule: AutomationRule = serde_json::from_value(json!({
            "id": 1, "api_key_hash": "fixture", "name": "Clean up old inactive downloads",
            "enabled": false, "trigger_config": {"Interval": {"minutes": 90}},
            "conditions": [
                {"type": "Age", "operator": "GreaterThan", "value": 24},
                {"type": "Inactive", "operator": "Equal", "value": 1},
            ],
            "action_config": {"action_type": "DeleteUsenet"},
        })).unwrap();

        let engine = AutomationEngine::new();
        let result = engine.execute_with_client(&rule, &client, Duration::from_secs(2)).await.unwrap();
        assert!(result.success);
        assert_eq!(result.total_items, 1);
        assert_eq!(actions.lock().unwrap().as_slice(), &[json!({
            "operation": "delete", "usenet_id": 1, "all": false,
        })]);

        rule.conditions = vec![Condition {
            r#type: ConditionType::ExpiresAt,
            operator: Operator::LessThan,
            value: 1.0,
        }];
        let result = engine.execute_with_client(&rule, &client, Duration::from_secs(2)).await.unwrap();
        assert_eq!(result.total_items, 0);
        assert_eq!(actions.lock().unwrap().len(), 1);

        let error = engine.execute_with_client(&rule, &client, Duration::from_secs(u64::MAX)).await.unwrap_err();
        assert_eq!(error, "Rule execution timeout is too large");
        assert_eq!(actions.lock().unwrap().len(), 1);

        rule.conditions.clear();
        assert!(engine.execute_with_client(&rule, &client, Duration::from_secs(2)).await.is_err());
        assert_eq!(actions.lock().unwrap().len(), 1);
        server.abort();
    }
}
