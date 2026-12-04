use crate::automation::database::Database;
use crate::automation::encryption::EncryptionService;
use crate::automation::engine::ExecutionResult;
use crate::automation::scheduler::{check_cron_min_gap, future_cron_job, to_scheduler_cron, AutomationScheduler, RULE_BUSY};
use crate::automation::types::*;
use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use leptos::logging::log;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub database: Arc<Database>,
    pub scheduler: Arc<AutomationScheduler>,
    pub max_rules_per_user: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ApiResponse<T> {
    pub success: bool,
    pub error: Option<String>,
    pub data: Option<T>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RuleLimitInfo {
    pub current_count: i64,
    pub max_rules: i64,
}

fn extract_api_key(headers: &HeaderMap) -> Option<String> {
    let authorization = headers.get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, key)| key);
    authorization.or_else(|| headers.get("x-api-key").and_then(|value| value.to_str().ok()))
        .map(str::trim)
        .filter(|key| !key.is_empty() && key.len() <= 500 && !key.chars().any(char::is_whitespace))
        .map(str::to_owned)
}

const MAX_LOG_LIMIT: i32 = 500;
const MAX_BULK_DELETE: usize = 1000;
const DEFAULT_LOG_LIMIT: i32 = 100;

async fn verify_api_key_with_torbox(api_key: &str) -> Result<(), StatusCode> {
    use crate::api::{ApiError, TorboxClient};
    match TorboxClient::new(api_key.to_string()).get_user(None).await {
        Ok(_) => Ok(()),
        Err(ApiError::HttpError { status_code: 200..=299, message }) if message.starts_with("JSON parse error") => Ok(()),
        Err(ApiError::HttpError { status_code: 401 | 403, .. }) | Err(ApiError::AuthenticationError) => {
            Err(StatusCode::UNAUTHORIZED)
        }
        Err(ApiError::HttpError { status_code: 429, .. }) | Err(ApiError::RateLimitError) => {
            Err(StatusCode::TOO_MANY_REQUESTS)
        }
        Err(_) => Err(StatusCode::BAD_GATEWAY),
    }
}

async fn get_api_key_hash(api_key: &str) -> String {
    EncryptionService::hash_api_key(api_key)
}

fn busy_rule_response() -> Response {
    (StatusCode::CONFLICT, Json(ApiResponse::<()> {
        success: false,
        error: Some(RULE_BUSY.to_owned()),
        data: None,
    })).into_response()
}

fn validate_rule(rule: &CreateRuleRequest) -> Result<(), String> {
    if rule.name.trim().is_empty() {
        return Err("Rule name cannot be empty".to_string());
    }
    
    if rule.name.len() > 200 {
        return Err("Rule name cannot exceed 200 characters".to_string());
    }
    
    if rule.conditions.is_empty() {
        return Err("At least one condition is required".to_string());
    }
    
    if rule.conditions.len() > 20 {
        return Err("Maximum of 20 conditions allowed".to_string());
    }
    
    for (idx, condition) in rule.conditions.iter().enumerate() {
        if matches!(rule.action_config.action_type, ActionType::DeleteUsenet) {
            if !condition.r#type.supports_usenet() {
                return Err(format!("Condition {} is unavailable for Usenet downloads", idx + 1));
            }
            let boolean_condition = matches!(condition.r#type,
                ConditionType::Inactive | ConditionType::DownloadFinished |
                ConditionType::Cached | ConditionType::DownloadPresent);
            if boolean_condition && !(matches!(condition.operator, Operator::Equal)
                && matches!(condition.value, 0.0 | 1.0))
            {
                return Err(format!("Condition {} requires Equal with 1 for yes or 0 for no", idx + 1));
            }
        }
        if condition.value.is_nan() {
            return Err(format!("Condition {}: value cannot be NaN", idx + 1));
        }
        
        if condition.value.is_infinite() {
            return Err(format!("Condition {}: value cannot be infinite", idx + 1));
        }
        
        if condition.value < -1_000_000_000.0 || condition.value > 1_000_000_000.0 {
            return Err(format!("Condition {}: value out of reasonable range", idx + 1));
        }
    }
    
    match &rule.trigger_config {
        TriggerConfig::Cron { expression } => {
            let expr = expression.trim();
            if expr.is_empty() {
                return Err("Cron expression cannot be empty".to_string());
            }
            
            let parts: Vec<&str> = expr.split_whitespace().collect();
            if parts.len() != 6 {
                return Err("Cron expression must have 6 fields (seconds minutes hours day month day-of-week)".to_string());
            }
            
            let scheduler_expr = to_scheduler_cron(expr)?;
            future_cron_job(tokio_cron_scheduler::Job::new_async(scheduler_expr.as_str(), |_, _| Box::pin(async {})))?;
            check_cron_min_gap(expr)?;
        }
        TriggerConfig::Interval { minutes } => {
            if *minutes < 30 {
                return Err("Interval must be at least 30 minutes".to_owned());
            }
            if *minutes > 525600 {
                return Err("Interval cannot exceed 525600 minutes (1 year)".to_string());
            }
        }
    }
    
    Ok(())
}

pub fn create_routes(
    database: Arc<Database>,
    scheduler: Arc<AutomationScheduler>,
    max_rules_per_user: i64,
) -> Router {
    let state = AppState { database, scheduler, max_rules_per_user };
    
    Router::new()
        .route("/api/automation/rules", get({
            let state = state.clone();
            move |headers: HeaderMap| {
                let state = state.clone();
                async move { get_rules(headers, state).await }
            }
        }).post({
            let state = state.clone();
            move |headers: HeaderMap, payload: Json<CreateRuleRequest>| {
                let state = state.clone();
                async move { create_rule(headers, state, payload).await }
            }
        }))
        .route("/api/automation/rules/{id}", get({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap| {
                let state = state.clone();
                async move { get_rule(id, headers, state).await }
            }
        }).put({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap, payload: Json<CreateRuleRequest>| {
                let state = state.clone();
                async move { update_rule(id, headers, state, payload).await }
            }
        }).delete({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap| {
                let state = state.clone();
                async move { delete_rule(id, headers, state).await }
            }
        }))
        .route("/api/automation/rules/{id}/logs", get({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap, query: Query<HashMap<String, String>>| {
                let state = state.clone();
                async move { get_rule_logs(id, headers, query, state).await }
            }
        }))
        .route("/api/automation/rules/{id}/next-run", get({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap| {
                let state = state.clone();
                async move { get_next_run_time(id, headers, state).await }
            }
        }))
        .route("/api/automation/rules/{id}/run", post({
            let state = state.clone();
            move |id: Path<i64>, headers: HeaderMap| {
                let state = state.clone();
                async move { force_run_rule(id, headers, state).await }
            }
        }))
        .route("/api/automation/rules/bulk-delete", post({
            let state = state.clone();
            move |headers: HeaderMap, payload: Json<serde_json::Value>| {
                let state = state.clone();
                async move { bulk_delete_rules(headers, state, payload).await }
            }
        }))
        .route("/api/automation/rules/limit", get({
            let state = state.clone();
            move |headers: HeaderMap| {
                let state = state.clone();
                async move { get_rule_limit(headers, state).await }
            }
        }))
        .route("/api/automation/health", get({
            let state = state.clone();
            move || {
                let state = state.clone();
                async move { health_check(state).await }
            }
        }))
}

async fn get_rules(
    headers: HeaderMap,
    state: AppState,
) -> Result<Json<ApiResponse<Vec<AutomationRule>>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    match state.database.get_rules_by_api_key(&api_key_hash).await {
        Ok(rules) => Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: Some(rules),
        })),
        Err(e) => {
            log!("Failed to get rules: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn get_rule(
    id: Path<i64>,
    headers: HeaderMap,
    state: AppState,
) -> Result<Json<ApiResponse<AutomationRule>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    match state.database.get_rule_by_id(*id, &api_key_hash).await {
        Ok(Some(rule)) => Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: Some(rule),
        })),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            log!("Failed to get rule: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[derive(Deserialize)]
struct CreateRuleRequest {
    name: String,
    enabled: Option<bool>,
    trigger_config: TriggerConfig,
    conditions: Vec<Condition>,
    action_config: ActionConfig,
}

async fn create_rule(
    headers: HeaderMap,
    state: AppState,
    payload: Json<CreateRuleRequest>,
) -> Result<Json<ApiResponse<AutomationRule>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if let Err(e) = validate_rule(&payload) {
        return Ok(Json(ApiResponse {
            success: false,
            error: Some(e),
            data: None,
        }));
    }

    let api_key_hash = get_api_key_hash(&api_key).await;

    let key_known = state.database.has_api_key(&api_key_hash).await.map_err(|e| {
        log!("Failed to check API key: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    if !key_known {
        if let Err(status) = verify_api_key_with_torbox(&api_key).await {
            return Err(status);
        }
    }

    let current_rule_count = state.database.count_rules_by_api_key(&api_key_hash).await
        .map_err(|e| {
            log!("Failed to count rules: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    if current_rule_count >= state.max_rules_per_user {
        return Ok(Json(ApiResponse {
            success: false,
            error: Some(format!("Maximum rule limit ({}) reached for this API key", state.max_rules_per_user)),
            data: None,
        }));
    }

    state.database.save_api_key(&api_key).await
        .map_err(|e| {
            log!("Failed to save API key: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let mut trigger_config = payload.trigger_config.clone();
    if let TriggerConfig::Interval { ref mut minutes } = trigger_config {
        if *minutes < 30 {
            *minutes = 30;
        }
    }

    let rule = AutomationRule {
        id: None,
        api_key_hash: api_key_hash.clone(),
        name: payload.name.clone(),
        enabled: payload.enabled.unwrap_or(true),
        trigger_config,
        conditions: payload.conditions.clone(),
        action_config: payload.action_config.clone(),
        created_at: None,
        updated_at: None,
    };

    match state.database.save_rule(&rule, state.max_rules_per_user).await {
        Ok(Some(rule_id)) => {
            let mut rule_with_id = rule;
            rule_with_id.id = Some(rule_id);

            let warning = AutomationScheduler::reconciliation_warning(state.scheduler.request_reconciliation()).await;
            Ok(Json(ApiResponse {
                success: true,
                error: warning,
                data: Some(rule_with_id),
            }))
        }
        Ok(None) => Ok(Json(ApiResponse {
            success: false,
            error: Some(format!("Maximum rule limit ({}) reached for this API key", state.max_rules_per_user)),
            data: None,
        })),
        Err(e) => {
            log!("Failed to create rule: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn update_rule(
    id: Path<i64>,
    headers: HeaderMap,
    state: AppState,
    payload: Json<CreateRuleRequest>,
) -> Result<Response, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if let Err(e) = validate_rule(&payload) {
        return Ok(Json(ApiResponse {
            success: false,
            error: Some(e),
            data: None::<AutomationRule>,
        }).into_response());
    }

    let api_key_hash = get_api_key_hash(&api_key).await;
    let Some(operation) = state.scheduler.try_lock_rule(*id, &api_key_hash) else {
        return Ok(busy_rule_response());
    };

    let existing_rule = state.database.get_rule_by_id(*id, &api_key_hash).await
        .map_err(|e| {
            log!("Failed to get rule: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let rule = existing_rule.ok_or(StatusCode::NOT_FOUND)?;

    let mut trigger_config = payload.trigger_config.clone();
    if let TriggerConfig::Interval { ref mut minutes } = trigger_config {
        if *minutes < 30 {
            *minutes = 30;
        }
    }

    let updated_rule = AutomationRule {
        id: Some(*id),
        api_key_hash: api_key_hash.clone(),
        name: payload.name.clone(),
        enabled: payload.enabled.unwrap_or(rule.enabled),
        trigger_config,
        conditions: payload.conditions.clone(),
        action_config: payload.action_config.clone(),
        created_at: rule.created_at,
        updated_at: None,
    };

    match state.database.save_rule(&updated_rule, state.max_rules_per_user).await {
        Ok(Some(_)) => {
            drop(operation);
            let warning = AutomationScheduler::reconciliation_warning(state.scheduler.request_reconciliation()).await;

            Ok(Json(ApiResponse {
                success: true,
                error: warning,
                data: Some(updated_rule),
            }).into_response())
        }
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            log!("Failed to update rule: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn delete_rule(
    id: Path<i64>,
    headers: HeaderMap,
    state: AppState,
) -> Result<Response, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;
    let Some(operation) = state.scheduler.try_lock_rule(*id, &api_key_hash) else {
        return Ok(busy_rule_response());
    };

    match state.database.delete_rule(*id, &api_key_hash).await {
        Ok(true) => {
            drop(operation);
            let warning = AutomationScheduler::reconciliation_warning(state.scheduler.request_reconciliation()).await;

            Ok(Json(ApiResponse::<()> {
                success: true,
                error: warning,
                data: None,
            }).into_response())
        }
        Ok(false) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            log!("Failed to delete rule: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn get_rule_logs(
    id: Path<i64>,
    headers: HeaderMap,
    query: Query<HashMap<String, String>>,
    state: AppState,
) -> Result<Json<ApiResponse<Vec<ExecutionLog>>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    let limit = query.get("limit")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(DEFAULT_LOG_LIMIT)
        .clamp(1, MAX_LOG_LIMIT);

    match state.database.get_execution_logs(Some(*id), &api_key_hash, limit).await {
        Ok(logs) => Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: Some(logs),
        })),
        Err(e) => {
            log!("Failed to get logs: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn get_next_run_time(
    id: Path<i64>,
    headers: HeaderMap,
    state: AppState,
) -> Result<Json<ApiResponse<Option<String>>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    let rule = state.database.get_rule_by_id(*id, &api_key_hash).await
        .map_err(|e| {
            log!("Failed to get rule: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .ok_or(StatusCode::NOT_FOUND)?;

    if !rule.enabled {
        return Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: None,
        }));
    }

    match state.scheduler.get_next_run_time(*id).await {
        Ok(Some(next_tick)) => {
            let formatted = next_tick.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
            Ok(Json(ApiResponse {
                success: true,
                error: None,
                data: Some(Some(formatted)),
            }))
        }
        Ok(None) => Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: None,
        })),
        Err(e) => {
            log!("Failed to get next run time: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn force_run_rule(
    id: Path<i64>,
    headers: HeaderMap,
    state: AppState,
) -> Result<Json<ApiResponse<ExecutionResult>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    let rule = state.database.get_rule_by_id(*id, &api_key_hash).await
        .map_err(|e| {
            log!("Failed to get rule: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let rule = rule.ok_or(StatusCode::NOT_FOUND)?;

    log!("Force running rule: {} (ID: {})", rule.name, id.0);

    match state.scheduler.run_now(&rule, &api_key).await {
        Ok(Some(result)) => Ok(Json(ApiResponse {
            success: true,
            error: None,
            data: Some(result),
        })),
        Ok(None) => Ok(Json(ApiResponse {
            success: false,
            error: Some(RULE_BUSY.to_owned()),
            data: None,
        })),
        Err(error) => {
            log!("Failed to execute or record rule {}: {}", id.0, error);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[derive(Debug, Deserialize)]
struct BulkDeleteRequest {
    rule_ids: Vec<i64>,
}

async fn bulk_delete_rules(
    headers: HeaderMap,
    state: AppState,
    payload: Json<serde_json::Value>,
) -> Result<Json<ApiResponse<serde_json::Value>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    let delete_request: BulkDeleteRequest = serde_json::from_value(payload.0)
        .map_err(|_| StatusCode::BAD_REQUEST)?;

    if delete_request.rule_ids.len() > MAX_BULK_DELETE {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    if delete_request.rule_ids.is_empty() {
        return Ok(Json(ApiResponse {
            success: false,
            error: Some("No rule IDs provided".to_string()),
            data: None,
        }));
    }

    let mut deleted_count = 0;
    let mut errors = Vec::new();
    let mut receipt = None;

    log!("Bulk delete request: {} rule IDs", delete_request.rule_ids.len());

    for rule_id in &delete_request.rule_ids {
        let Some(operation) = state.scheduler.try_lock_rule(*rule_id, &api_key_hash) else {
            errors.push(format!("Rule {rule_id}: {RULE_BUSY}"));
            continue;
        };
        match state.database.delete_rule(*rule_id, &api_key_hash).await {
            Ok(true) => {
                drop(operation);
                receipt = state.scheduler.request_reconciliation();
                deleted_count += 1;
                log!("Successfully deleted rule {}", rule_id);
            }
            Ok(false) => {
                let error_msg = format!("Rule {} not found or access denied", rule_id);
                errors.push(error_msg.clone());
                log!("{}", error_msg);
            }
            Err(e) => {
                let error_msg = format!("Failed to delete rule {}: {}", rule_id, e);
                errors.push(error_msg.clone());
                log!("{}", error_msg);
            }
        }
    }

    log!("Bulk delete completed: {} deleted, {} errors", deleted_count, errors.len());

    let warning = if deleted_count > 0 {
        AutomationScheduler::reconciliation_warning(receipt).await
    } else {
        None
    };

    if errors.is_empty() {
        Ok(Json(ApiResponse {
            success: true,
            error: warning,
            data: Some(serde_json::json!({
                "deleted_count": deleted_count,
                "total_requested": delete_request.rule_ids.len()
            })),
        }))
    } else {
        let mut message = format!("Deleted {} of {} rules. Errors: {}", deleted_count, delete_request.rule_ids.len(), errors.join("; "));
        if let Some(warning) = warning {
            message.push(' ');
            message.push_str(&warning);
        }
        Ok(Json(ApiResponse {
            success: deleted_count > 0,
            error: Some(message),
            data: Some(serde_json::json!({
                "deleted_count": deleted_count,
                "total_requested": delete_request.rule_ids.len(),
                "errors": errors
            })),
        }))
    }
}

async fn get_rule_limit(
    headers: HeaderMap,
    state: AppState,
) -> Result<Json<ApiResponse<RuleLimitInfo>>, StatusCode> {
    let api_key = extract_api_key(&headers)
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let api_key_hash = get_api_key_hash(&api_key).await;

    let current_count = state.database.count_rules_by_api_key(&api_key_hash).await
        .map_err(|e| {
            log!("Failed to count rules: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    Ok(Json(ApiResponse {
        success: true,
        error: None,
        data: Some(RuleLimitInfo {
            current_count,
            max_rules: state.max_rules_per_user,
        }),
    }))
}

async fn health_check(state: AppState) -> Json<ApiResponse<serde_json::Value>> {
    let mut status = serde_json::json!({
        "database": "unknown",
        "scheduler": "unknown"
    });

    match state.database.get_all_api_key_hashes().await {
        Ok(_) => {
            status["database"] = serde_json::json!("ok");
        }
        Err(e) => {
            log!("Database health check failed: {}", e);
            status["database"] = serde_json::json!("error");
        }
    }

    status["scheduler"] = serde_json::json!(state.scheduler.health().await);

    Json(ApiResponse {
        success: status["database"] == "ok" && status["scheduler"] == "running",
        error: None,
        data: Some(status),
    })
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn headers(key: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", key.parse().unwrap());
        headers
    }

    fn request(name: &str, trigger: TriggerConfig) -> Json<CreateRuleRequest> {
        Json(CreateRuleRequest {
            name: name.to_owned(),
            enabled: Some(true),
            trigger_config: trigger,
            conditions: vec![Condition {
                r#type: ConditionType::Age,
                operator: Operator::GreaterThan,
                value: 72.0,
            }],
            action_config: ActionConfig { action_type: ActionType::Delete, params: None },
        })
    }

    async fn state() -> AppState {
        let database = Arc::new(Database::new(":memory:").await.unwrap());
        let scheduler = Arc::new(AutomationScheduler::new(database.clone(), 130).await.unwrap());
        AppState { database, scheduler, max_rules_per_user: 10 }
    }

    #[tokio::test]
    async fn running_rule_blocks_only_its_owner_mutations() {
        let state = state().await;
        state.scheduler.start().await.unwrap();
        state.database.save_api_key("fixture-owner").await.unwrap();
        let owner = headers("fixture-owner");
        let hash = get_api_key_hash("fixture-owner").await;
        let trigger = TriggerConfig::Interval { minutes: 90 };
        let first = create_rule(owner.clone(), state.clone(), request("First", trigger.clone()))
            .await.unwrap().0.data.unwrap().id.unwrap();
        let second = create_rule(owner.clone(), state.clone(), request("Second", trigger.clone()))
            .await.unwrap().0.data.unwrap().id.unwrap();

        let operation = state.scheduler.try_lock_rule(first, &hash).unwrap();
        let update = update_rule(Path(first), owner.clone(), state.clone(), request("Edited", trigger))
            .await.unwrap();
        assert_eq!(update.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(update.into_body(), 4096).await.unwrap();
        let body: ApiResponse<Value> = serde_json::from_slice(&body).unwrap();
        assert!(!body.success);
        assert_eq!(body.error.as_deref(), Some(RULE_BUSY));

        let delete = delete_rule(Path(first), owner.clone(), state.clone()).await.unwrap();
        assert_eq!(delete.status(), StatusCode::CONFLICT);
        let wrong_owner = delete_rule(Path(first), headers("other-owner"), state.clone()).await;
        assert!(matches!(wrong_owner, Err(StatusCode::NOT_FOUND)));

        let bulk = bulk_delete_rules(owner.clone(), state.clone(), Json(json!({"rule_ids": [first, second]})))
            .await.unwrap().0;
        assert!(bulk.success);
        assert!(bulk.error.as_deref().unwrap().contains(RULE_BUSY));
        assert_eq!(bulk.data.unwrap()["deleted_count"], 1);
        assert_eq!(state.database.get_rule_by_id(first, &hash).await.unwrap().unwrap().name, "First");
        assert!(state.database.get_rule_by_id(second, &hash).await.unwrap().is_none());

        drop(operation);
        let delete = delete_rule(Path(first), owner, state.clone()).await.unwrap();
        assert_eq!(delete.status(), StatusCode::OK);
        assert!(state.database.get_rule_by_id(first, &hash).await.unwrap().is_none());
        state.scheduler.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn impossible_cron_rejected_but_existing_bad_schedule_does_not_hide_new_writes() {
        let state = state().await;
        let key = "fixture-owner";
        let owner = headers(key);
        let trigger = TriggerConfig::Cron { expression: "0 0 0 31 2 *".to_owned() };
        let payload = request("Impossible", trigger);
        let rejected = create_rule(owner.clone(), state.clone(), payload).await.unwrap().0;
        assert!(!rejected.success);
        assert!(rejected.error.unwrap().contains("no future run times"));

        let hash = state.database.save_api_key(key).await.unwrap();
        let legacy: AutomationRule = serde_json::from_value(json!({
            "name": "Invalid legacy rule", "api_key_hash": hash, "enabled": true,
            "trigger_config": {"Cron": {"expression": "0 0 0 31 2 *"}},
            "conditions": [{"type": "Age", "operator": "GreaterThan", "value": 72.0}],
            "action_config": {"action_type": "Delete"},
        })).unwrap();
        let legacy_id = state.database.save_rule(&legacy, 10).await.unwrap().unwrap();
        state.scheduler.start().await.unwrap();

        let degraded = health_check(state.clone()).await.0;
        assert!(!degraded.success);
        assert_eq!(degraded.data.unwrap()["scheduler"], "degraded");

        let saved = create_rule(owner.clone(), state.clone(),
            request("Valid", TriggerConfig::Interval { minutes: 90 })).await.unwrap().0;
        assert!(saved.success);
        assert!(saved.error.unwrap().contains("change was saved"));
        let saved_id = saved.data.unwrap().id.unwrap();
        assert!(state.database.get_rule_by_id(saved_id, &hash).await.unwrap().is_some());
        assert!(state.scheduler.get_next_run_time(saved_id).await.unwrap().is_some());

        let delete = delete_rule(Path(legacy_id), owner, state.clone()).await.unwrap();
        assert_eq!(delete.status(), StatusCode::OK);
        let recovered = health_check(state.clone()).await.0;
        assert!(recovered.success);
        assert_eq!(recovered.data.unwrap()["scheduler"], "running");
        state.scheduler.shutdown().await.unwrap();
    }
}
