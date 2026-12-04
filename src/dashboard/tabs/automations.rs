use leptos::prelude::*;
#[cfg(feature = "hydrate")]
use leptos::task::spawn_local;
#[cfg(feature = "hydrate")]
use web_sys;
#[cfg(feature = "hydrate")]
use wasm_bindgen_futures;
#[cfg(feature = "hydrate")]
use wasm_bindgen::JsCast;
#[cfg(feature = "hydrate")]
use js_sys;
use std::sync::Arc;
use crate::notifications::{use_confirmation, show_confirmation, ConfirmationVariant};
use crate::dashboard::components::loading_spinner::{LoadingSpinner, SpinnerSize, SpinnerVariant};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutomationRule {
    pub id: Option<i64>,
    pub name: String,
    pub enabled: bool,
    pub trigger_config: serde_json::Value,
    pub conditions: Vec<serde_json::Value>,
    pub action_config: serde_json::Value,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProcessedItem {
    pub id: i32,
    pub name: String,
    pub action: String,
    pub success: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecutionLog {
    pub id: Option<i64>,
    pub rule_id: i64,
    pub rule_name: String,
    pub api_key_hash: String,
    pub execution_type: String,
    pub items_processed: i32,
    #[serde(default)]
    pub total_items: Option<i32>,
    pub success: bool,
    pub error_message: Option<String>,
    pub processed_items: Option<Vec<ProcessedItem>>,
    pub executed_at: Option<String>,
    #[serde(default)]
    pub partial: Option<bool>,
}

fn rule_save_failure_message(status: u16, body: &str) -> Option<String> {
    let parsed = serde_json::from_str::<ApiResponse<serde_json::Value>>(body).ok();
    if matches!(status, 200 | 201) {
        return match parsed {
            Some(response) if !response.success => {
                Some(response.error.unwrap_or_else(|| "Failed to save".to_string()))
            }
            _ => None,
        };
    }
    if let Some(message) = parsed.and_then(|response| response.error) {
        return Some(message);
    }
    Some(match status {
        401 => "TorBox did not accept this API key".to_string(),
        429 => "Too many requests. Try again in a minute.".to_string(),
        502 => "Could not reach TorBox. Try again.".to_string(),
        _ if body.trim().is_empty() => format!("Failed to save: HTTP {}", status),
        _ => format!("Failed to save: {}", body.trim()),
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ApiResponse<T> {
    pub success: bool,
    pub error: Option<String>,
    pub data: Option<T>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CreateRuleRequest {
    name: String,
    enabled: Option<bool>,
    trigger_config: serde_json::Value,
    conditions: Vec<serde_json::Value>,
    action_config: serde_json::Value,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RuleLimitInfo {
    pub current_count: i64,
    pub max_rules: i64,
}

#[component]
pub fn AutomationsTab() -> impl IntoView {
    let rules = RwSignal::new(Vec::<AutomationRule>::new());
    let loading = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let show_create_modal = RwSignal::new(false);
    let editing_rule_id = RwSignal::new(None::<i64>);
    let preset_data = RwSignal::new(None::<(String, u32, String, String, f64, String)>);
    let rule_logs = RwSignal::new(std::collections::HashMap::<i64, Vec<ExecutionLog>>::new());
    let next_run_times = RwSignal::new(std::collections::HashMap::<i64, Option<String>>::new());
    let confirmation_state = use_confirmation();
    let rule_limit = RwSignal::new(None::<RuleLimitInfo>);
    let selected_rules = RwSignal::new(std::collections::HashSet::<i64>::new());
    let run_feedback = RwSignal::new(None::<(bool, String)>);
    let running_rules = RwSignal::new(std::collections::HashSet::<i64>::new());
    let expanded_items = RwSignal::new(std::collections::HashSet::<i64>::new());

    let fetch_rules = move || {
        #[cfg(feature = "hydrate")]
        {
            loading.set(true);
            error.set(None);
            spawn_local(async move {
                if let Some(window) = web_sys::window() {
                    if let Ok(Some(storage)) = window.local_storage() {
                        if let Ok(Some(api_key)) = storage.get_item("api_key") {
                            if !api_key.is_empty() {
                                let url = "/api/automation/rules";
                                let headers = web_sys::Headers::new().unwrap();
                                headers.set("Authorization", &format!("Bearer {}", api_key)).unwrap();
                                
                                let init = {
                                    let mut i = web_sys::RequestInit::new();
                                    i.set_method("GET");
                                    i.set_headers(&headers);
                                    i
                                };
                                
                                let promise = window.fetch_with_str_and_init(url, &init);
                                let future = wasm_bindgen_futures::JsFuture::from(promise);
                                
                                if let Ok(response) = future.await {
                                    let resp: web_sys::Response = response.dyn_into().unwrap();
                                    if resp.status() == 200 {
                                        let text_promise = resp.text().unwrap();
                                        let text_future = wasm_bindgen_futures::JsFuture::from(text_promise);
                                        if let Ok(text_value) = text_future.await {
                                            if let Some(text) = text_value.as_string() {
                                                if let Ok(api_response) = serde_json::from_str::<ApiResponse<Vec<AutomationRule>>>(&text) {
                                                    if let Some(data) = api_response.data {
                                                        rules.set(data);
                                                    } else if let Some(err) = api_response.error {
                                                        error.set(Some(err));
                                                    }
                                                } else {
                                                    error.set(Some("Failed to parse response".to_string()));
                                                }
                                            } else {
                                                error.set(Some("Response is not a string".to_string()));
                                            }
                                        } else {
                                            error.set(Some("Failed to read response text".to_string()));
                                        }
                                    } else {
                                        error.set(Some(format!("Failed to fetch rules: {}", resp.status())));
                                    }
                                } else {
                                    error.set(Some("Network request failed".to_string()));
                                }
                            } else {
                                error.set(Some("No API key found".to_string()));
                            }
                        } else {
                            error.set(Some("No API key found".to_string()));
                        }
                    }
                }
                loading.set(false);
            });
        }
    };

    let fetch_rule_limit = move || {
        #[cfg(feature = "hydrate")]
        {
            spawn_local(async move {
                if let Some(window) = web_sys::window() {
                    if let Ok(Some(storage)) = window.local_storage() {
                        if let Ok(Some(api_key)) = storage.get_item("api_key") {
                            if !api_key.is_empty() {
                                let url = "/api/automation/rules/limit";
                                let headers = web_sys::Headers::new().unwrap();
                                headers.set("Authorization", &format!("Bearer {}", api_key)).unwrap();
                                
                                let init = {
                                    let mut i = web_sys::RequestInit::new();
                                    i.set_method("GET");
                                    i.set_headers(&headers);
                                    i
                                };
                                
                                let promise = window.fetch_with_str_and_init(url, &init);
                                let future = wasm_bindgen_futures::JsFuture::from(promise);
                                
                                if let Ok(response) = future.await {
                                    let resp: web_sys::Response = response.dyn_into().unwrap();
                                    if resp.status() == 200 {
                                        let text_promise = resp.text().unwrap();
                                        let text_future = wasm_bindgen_futures::JsFuture::from(text_promise);
                                        if let Ok(text_value) = text_future.await {
                                            if let Some(text) = text_value.as_string() {
                                                if let Ok(api_response) = serde_json::from_str::<ApiResponse<RuleLimitInfo>>(&text) {
                                                    if let Some(data) = api_response.data {
                                                        rule_limit.set(Some(data));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }
    };

    fetch_rules();
    fetch_rule_limit();

    Effect::new(move |_| {
        let rules_clone = rules.get();
        for rule in rules_clone {
            if let Some(id) = rule.id {
                #[cfg(feature = "hydrate")]
                {
                    let rule_logs_clone = rule_logs.clone();
                    spawn_local(async move {
                        if let Some(window) = web_sys::window() {
                            if let Ok(Some(storage)) = window.local_storage() {
                                if let Ok(Some(api_key)) = storage.get_item("api_key") {
                                    if !api_key.is_empty() {
                                        let url = format!("/api/automation/rules/{}/logs?limit=10", id);
                                        let headers = web_sys::Headers::new().unwrap();
                                        headers.set("Authorization", &format!("Bearer {}", api_key)).unwrap();
                                        
                                        let init = {
                                            let mut i = web_sys::RequestInit::new();
                                            i.set_method("GET");
                                            i.set_headers(&headers);
                                            i
                                        };
                                        
                                        let promise = window.fetch_with_str_and_init(&url, &init);
                                        let future = wasm_bindgen_futures::JsFuture::from(promise);
                                        
                                        if let Ok(response) = future.await {
                                            let resp: web_sys::Response = response.dyn_into().unwrap();
                                            if resp.status() == 200 {
                                                let text_promise = resp.text().unwrap();
                                                let text_future = wasm_bindgen_futures::JsFuture::from(text_promise);
                                                if let Ok(text_value) = text_future.await {
                                                    if let Some(text) = text_value.as_string() {
                                                        if let Ok(api_response) = serde_json::from_str::<ApiResponse<Vec<ExecutionLog>>>(&text) {
                                                            if let Some(logs) = api_response.data {
                                                                rule_logs_clone.update(|map| {
                                                                    map.insert(id, logs);
                                                                });
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
    });

    let toggle_rule = move |rule_id: i64, current_enabled: bool, rule: AutomationRule| {
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            let url = format!("/api/automation/rules/{rule_id}");
            let body = serde_json::json!({
                "name": rule.name,
                "enabled": !current_enabled,
                "trigger_config": rule.trigger_config,
                "conditions": rule.conditions,
                "action_config": rule.action_config,
            }).to_string();
            match automation_response::<AutomationRule>(&url, "PUT", Some(body)).await {
                Ok(response) => {
                    fetch_rules();
                    fetch_rule_limit();
                    error.set(response.error);
                }
                Err(message) => error.set(Some(message)),
            }
        });
    };

    let delete_rule = move |rule_id: i64| {
        #[cfg(feature = "hydrate")]
        spawn_local(async move {
            let url = format!("/api/automation/rules/{rule_id}");
            match automation_response::<()>(&url, "DELETE", None).await {
                Ok(response) => {
                    selected_rules.update(|set| { set.remove(&rule_id); });
                    fetch_rules();
                    fetch_rule_limit();
                    error.set(response.error);
                }
                Err(message) => error.set(Some(message)),
            }
        });
    };

    let open_preset = move |name, minutes, condition, operator, value, action| {
        editing_rule_id.set(None);
        preset_data.set(Some((name, minutes, condition, operator, value, action)));
        show_create_modal.set(true);
    };

    view! {
            <div class="flex flex-col w-full mt-10 sm:mt-12">
            <div class="mb-6">
                <div class="flex flex-col sm:flex-row items-start sm:items-center gap-4 mb-6">
                    <div class="flex flex-col sm:flex-row items-start sm:items-center gap-3 sm:ml-auto">
                        <Show when=move || rule_limit.get().is_some()>
                            <div class="text-sm" style="color: var(--text-secondary);">
                                {move || {
                                    if let Some(limit_info) = rule_limit.get() {
                                        format!("Rules: {}/{}", limit_info.current_count, limit_info.max_rules)
                                    } else {
                                        "".to_string()
                                    }
                                }}
                            </div>
                        </Show>
                        <button
                            class="px-4 py-2 rounded-lg font-medium transition-colors whitespace-nowrap shrink-0 self-start sm:self-center disabled:opacity-50 disabled:cursor-not-allowed"
                            style:background-color=move || {
                                if let Some(limit_info) = rule_limit.get() {
                                    if limit_info.current_count >= limit_info.max_rules {
                                        "var(--bg-disabled, #6b7280)"
                                    } else {
                                        "var(--accent-primary)"
                                    }
                                } else {
                                    "var(--accent-primary)"
                                }
                            }
                            style:color="var(--text-on-accent)"
                            style:width="fit-content"
                            style:max-width="none"
                            style:flex="0 0 auto"
                            disabled=move || {
                                if let Some(limit_info) = rule_limit.get() {
                                    limit_info.current_count >= limit_info.max_rules
                                } else {
                                    false
                                }
                            }
                            on:click=move |_| {
                                if let Some(limit_info) = rule_limit.get() {
                                    if limit_info.current_count < limit_info.max_rules {
                                        editing_rule_id.set(None);
                                        show_create_modal.set(true);
                                    }
                                } else {
                                    editing_rule_id.set(None);
                                    show_create_modal.set(true);
                                }
                            }
                        >
                            "+ Create Rule"
                        </button>
                    </div>
                </div>

                <Show when=move || !loading.get()>
                    <div class="mb-6 p-6 rounded-lg border" style="background-color: var(--bg-card); border-color: var(--border-secondary);">
                        <h3 class="text-lg font-semibold mb-3" style="color: var(--text-primary); line-height: 1.5;">
                            "Quick Start Presets"
                        </h3>
                        <p class="text-sm mb-4" style="color: var(--text-secondary); line-height: 1.5;">
                            "Choose a preset to review and save its rule."
                        </p>
                        <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-3">
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Delete Inactive Torrents".to_string(), 30, "Inactive".to_string(), "GreaterThan".to_string(), 0.0, "Delete".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Delete Inactive"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Removes inactive torrents every 30 min"
                                </div>
                            </button>
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Delete Stalled Torrents".to_string(), 30, "StalledTime".to_string(), "GreaterThan".to_string(), 1.0, "Delete".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Delete Stalled"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Removes stalled torrents (>1h) every 30 min"
                                </div>
                            </button>
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Stop Seeding After Ratio Target".to_string(), 30, "SeedingRatio".to_string(), "GreaterThan".to_string(), 1.0, "StopSeeding".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Stop at Ratio Target"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Stops seeding when ratio > 1.0"
                                </div>
                            </button>
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Stop After Seeding Time".to_string(), 60, "SeedingTime".to_string(), "GreaterThan".to_string(), 48.0, "StopSeeding".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Stop After 48h"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Stops seeding after 48 hours"
                                </div>
                            </button>
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Delete Old Torrents".to_string(), 60, "Age".to_string(), "GreaterThan".to_string(), 720.0, "Delete".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Delete Old (30 days)"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Deletes torrents older than 30 days"
                                </div>
                            </button>
                            <button
                                class="p-4 rounded-lg border text-left transition-colors hover:opacity-90 w-full"
                                style="background-color: var(--bg-secondary); border-color: var(--border-secondary); color: var(--text-primary); display: flex; flex-direction: column; align-items: flex-start;"
                                on:click=move |_| open_preset("Delete Completed".to_string(), 60, "DownloadFinished".to_string(), "Equal".to_string(), 1.0, "Delete".to_string())
                            >
                                <div class="font-semibold mb-1.5" style="line-height: 1.5;">"Delete Completed"</div>
                                <div class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                    "Deletes finished downloads"
                                </div>
                            </button>
                        </div>
                    </div>
                </Show>
                
                <Show when=move || run_feedback.with(Option::is_some)>
                    <div role="status" class="mb-4 p-4 rounded-lg" style=move || {
                        if run_feedback.with(|feedback| feedback.as_ref().is_some_and(|(success, _)| *success)) {
                            "background: var(--bg-tertiary); color: var(--success);"
                        } else {
                            "background: var(--bg-tertiary); color: var(--error);"
                        }
                    }>
                        {move || run_feedback.with(|feedback| feedback.as_ref().map(|(_, message)| message.clone()).unwrap_or_default())}
                    </div>
                </Show>

                <Show when=move || error.get().is_some()>
                    <div class="mb-4 p-4 rounded-lg" style="background-color: var(--bg-error); color: var(--text-error); line-height: 1.5;">
                        {move || error.get().unwrap_or_default()}
                    </div>
                </Show>

                <Show when=move || loading.get()>
                    <div class="text-center py-8" style="color: var(--text-secondary); line-height: 1.5;">
                        "Loading automations..."
                    </div>
                </Show>


                <Show when=move || !loading.get() && !rules.get().is_empty()>
                    <div class="space-y-4">
                        <div class="flex items-center justify-between p-4 rounded-lg border mb-4" style="background-color: var(--bg-card); border-color: var(--border-secondary);">
                                <div class="flex items-center gap-4">
                                    <div class="flex items-center gap-3">
                                        <input
                                            type="checkbox"
                                            class="w-5 h-5 rounded cursor-pointer"
                                            style="accent-color: var(--accent-primary);"
                                            checked=move || {
                                                let rules_list = rules.get();
                                                !rules_list.is_empty() && rules_list.iter().all(|rule| {
                                                    rule.id.map(|id| selected_rules.get().contains(&id)).unwrap_or(false)
                                                })
                                            }
                                            on:change=move |ev| {
                                                let checked = event_target_checked(&ev);
                                                let rules_list = rules.get();
                                                selected_rules.update(|set| {
                                                    if checked {
                                                        for rule in &rules_list {
                                                            if let Some(id) = rule.id {
                                                                set.insert(id);
                                                            }
                                                        }
                                                    } else {
                                                        for rule in &rules_list {
                                                            if let Some(id) = rule.id {
                                                                set.remove(&id);
                                                            }
                                                        }
                                                    }
                                                });
                                            }
                                        />
                                        <span class="text-sm font-medium" style="color: var(--text-primary);">
                                            "Select All"
                                        </span>
                                    </div>
                                    <Show when=move || !selected_rules.get().is_empty()>
                                        <div class="text-sm" style="color: var(--text-secondary);">
                                            {move || format!("{} rule(s) selected", selected_rules.get().len())}
                                        </div>
                                    </Show>
                                </div>
                                <Show when=move || !selected_rules.get().is_empty()>
                                    <button
                                    class="px-4 py-2 text-sm font-medium rounded-lg transition-all border"
                                    style="background-color: var(--bg-error, #ef4444); color: var(--text-on-accent); border-color: var(--bg-error, #ef4444); line-height: 1.5;"
                                    on:click=move |_| {
                                        let selected_ids: Vec<i64> = selected_rules.get().into_iter().collect();
                                        if !selected_ids.is_empty() {
                                            let selected_ids_clone = selected_ids.clone();
                                            show_confirmation(
                                                confirmation_state.clone(),
                                                "Delete Selected Rules".to_string(),
                                                format!("Are you sure you want to delete {} rule(s)? This action cannot be undone.", selected_ids_clone.len()),
                                                move || {
                                                    let ids_to_delete = selected_ids_clone.clone();
                                                    #[cfg(feature = "hydrate")]
                                                    {
                                                        spawn_local(async move {
                                                            if let Some(window) = web_sys::window() {
                                                                if let Ok(Some(storage)) = window.local_storage() {
                                                                    if let Ok(Some(api_key)) = storage.get_item("api_key") {
                                                                        if !api_key.is_empty() {
                                                                            let headers = web_sys::Headers::new().unwrap();
                                                                            headers.set("Authorization", &format!("Bearer {}", api_key)).unwrap();
                                                                            headers.set("Content-Type", "application/json").unwrap();

                                                                            let body = serde_json::json!({ "rule_ids": ids_to_delete });
                                                                            let body_str = serde_json::to_string(&body).unwrap();
                                                                            let body_js = wasm_bindgen::JsValue::from_str(&body_str);

                                                                            let init = {
                                                                                let mut i = web_sys::RequestInit::new();
                                                                                i.set_method("POST");
                                                                                i.set_headers(&headers);
                                                                                i.set_body(&body_js);
                                                                                i
                                                                            };

                                                                            let promise = window.fetch_with_str_and_init("/api/automation/rules/bulk-delete", &init);
                                                                            let future = wasm_bindgen_futures::JsFuture::from(promise);

                                                                            if let Ok(response) = future.await {
                                                                                let resp: web_sys::Response = response.dyn_into().unwrap();
                                                                                if resp.status() == 200 {
                                                                                    let text_promise = resp.text().unwrap();
                                                                                    let text_future = wasm_bindgen_futures::JsFuture::from(text_promise);
                                                                                    if let Ok(text_value) = text_future.await {
                                                                                        if let Some(text) = text_value.as_string() {
                                                                                            if let Ok(api_response) = serde_json::from_str::<ApiResponse<serde_json::Value>>(&text) {
                                                                                                if api_response.success {
                                                                                                    selected_rules.set(std::collections::HashSet::new());
                                                                                                    fetch_rules();
                                                                                                    fetch_rule_limit();
                                                                                                    error.set(api_response.error);
                                                                                                } else {
                                                                                                    error.set(Some(api_response.error.unwrap_or_else(|| "Failed to delete rules".to_string())));
                                                                                                }
                                                                                            } else {
                                                                                                error.set(Some("Failed to parse response".to_string()));
                                                                                            }
                                                                                        } else {
                                                                                            error.set(Some("Invalid response format".to_string()));
                                                                                        }
                                                                                    } else {
                                                                                        error.set(Some("Failed to read response".to_string()));
                                                                                    }
                                                                                } else {
                                                                                    error.set(Some(format!("Failed to delete rules: {}", resp.status())));
                                                                                }
                                                                            } else {
                                                                                error.set(Some("Network request failed".to_string()));
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        });
                                                    }
                                                },
                                                ConfirmationVariant::Danger,
                                                Some("Delete".to_string()),
                                                None
                                            );
                                        }
                                    }
                                >
                                        "Delete Selected"
                                    </button>
                                </Show>
                        </div>
                        {move || {
                            rules.get().into_iter().map(|rule| {
                                let rule_id = rule.id;
                                let rule_name_for_delete = rule.name.clone();
                                let logs_for_rule = move || {
                                    if let Some(id) = rule_id {
                                        rule_logs.get().get(&id).cloned().unwrap_or_default()
                                    } else {
                                        Vec::new()
                                    }
                                };
                                let format_timestamp = move |timestamp_str: String| -> String {
                                    #[cfg(feature = "hydrate")]
                                    {
                                        if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&timestamp_str) {
                                            let utc_timestamp = parsed.timestamp_millis();
                                            if let Some(_window) = web_sys::window() {
                                                let js_date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(utc_timestamp as f64));
                                                let month = js_date.get_month() as u32;
                                                let day = js_date.get_date() as u32;
                                                let year = js_date.get_full_year() as u32;
                                                let hours = js_date.get_hours() as u32;
                                                let minutes = js_date.get_minutes() as u32;
                                                let am_pm = if hours < 12 { "AM" } else { "PM" };
                                                let display_hours = if hours == 0 { 12 } else if hours > 12 { hours - 12 } else { hours };
                                                let month_names = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
                                                format!("{} {}, {} at {}:{:02} {}", month_names[month as usize], day, year, display_hours, minutes, am_pm)
                                            } else {
                                                timestamp_str
                                            }
                                        } else {
                                            timestamp_str
                                        }
                                    }
                                    #[cfg(not(feature = "hydrate"))]
                                    {
                                        timestamp_str
                                    }
                                };
                                let last_run = move || {
                                    logs_for_rule().first().and_then(|log| log.executed_at.clone())
                                };
                                let run_count = move || logs_for_rule().len();
                                let last_result = move || {
                                    logs_for_rule().first().map(|log| {
                                        let total = log.total_items.unwrap_or(log.items_processed);
                                        (log.success, log.items_processed, total, log.error_message.clone(), log.processed_items.clone(), log.partial.unwrap_or(false))
                                    })
                                };
                                let expanded_items_clone = expanded_items.clone();
                                let is_expanded = move || {
                                    if let Some(id) = rule_id {
                                        expanded_items_clone.get().contains(&id)
                                    } else {
                                        false
                                    }
                                };
                                let expanded_items_toggle = expanded_items.clone();
                                let toggle_expanded = move |_| {
                                    if let Some(id) = rule_id {
                                        expanded_items_toggle.update(|set| {
                                            if set.contains(&id) {
                                                set.remove(&id);
                                            } else {
                                                set.insert(id);
                                            }
                                        });
                                    }
                                };
                                let next_run = move || {
                                    if let Some(id) = rule_id {
                                        next_run_times.get().get(&id).cloned().flatten()
                                    } else {
                                        None
                                    }
                                };
                                let rule_id_for_checkbox = rule_id;
                                let is_selected = move || {
                                    if let Some(id) = rule_id_for_checkbox {
                                        selected_rules.get().contains(&id)
                                    } else {
                                        false
                                    }
                                };
                                view! {
                                    <div 
                                        class="p-4 rounded-lg border transition-colors"
                                        style="background-color: var(--bg-card); border-color: var(--border-secondary);"
                                    >
                                        <div class="flex items-center justify-between">
                                            <div class="flex-1">
                                                <div class="flex items-center space-x-3 mb-2">
                                                    <input
                                                        type="checkbox"
                                                        class="w-5 h-5 rounded cursor-pointer"
                                                        style="accent-color: var(--accent-primary);"
                                                        checked=move || is_selected()
                                                        on:change=move |ev| {
                                                            if let Some(id) = rule_id_for_checkbox {
                                                                let checked = event_target_checked(&ev);
                                                                selected_rules.update(|set| {
                                                                    if checked {
                                                                        set.insert(id);
                                                                    } else {
                                                                        set.remove(&id);
                                                                    }
                                                                });
                                                            }
                                                        }
                                                    />
                                                    <h3 class="text-lg font-semibold" style="color: var(--text-primary); line-height: 1.5;">
                                                        {rule.name.clone()}
                                                    </h3>
                                                    <span 
                                                        class="px-2 py-1 text-xs rounded"
                                                        style={move || {
                                                            if rule.enabled {
                                                                "background-color: var(--bg-success); color: var(--text-success);"
                                                            } else {
                                                                "background-color: var(--bg-secondary); color: var(--text-secondary);"
                                                            }
                                                        }}
                                                    >
                                                        {if rule.enabled { "Enabled" } else { "Disabled" }}
                                                    </span>
                                                </div>
                                                <div class="space-y-1 mt-2">
                                                    <p class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                                        {move || {
                                                            let count = run_count();
                                                            if count > 0 {
                                                                format!("Ran {} time{}", count, if count == 1 { "" } else { "s" })
                                                            } else {
                                                                "Never run".to_string()
                                                            }
                                                        }}
                                                    </p>
                                                    <Show when=move || last_run().is_some()>
                                                        <p class="text-xs" style="color: var(--text-secondary); line-height: 1.5;">
                                                            {move || {
                                                                if let Some(time) = last_run() {
                                                                    format!("Last run: {}", format_timestamp(time))
                                                                } else {
                                                                    String::new()
                                                                }
                                                            }}
                                                        </p>
                                                    </Show>
                                                    <Show when=move || rule.enabled && next_run().is_some()>
                                                        <p class="text-xs" style="color: var(--text-primary); line-height: 1.5;">
                                                            {move || {
                                                                if let Some(time) = next_run() {
                                                                    format!("Next run: {}", format_timestamp(time))
                                                                } else {
                                                                    String::new()
                                                                }
                                                            }}
                                                        </p>
                                                    </Show>
                                                    <Show when=move || last_result().is_some()>
                                                        <div class="space-y-2">
                                                            <p class="text-sm font-medium" style={move || {
                                                                if let Some((success, _, _, _, _, partial)) = last_result() {
                                                                    if success && !partial {
                                                                        "color: var(--text-success); line-height: 1.5;"
                                                                    } else if partial {
                                                                        "color: var(--text-warning); line-height: 1.5;"
                                                                    } else {
                                                                        "color: var(--text-error); line-height: 1.5;"
                                                                    }
                                                                } else {
                                                                    "color: var(--text-secondary); line-height: 1.5;"
                                                                }
                                                            }}>
                                                                {move || {
                                                                    if let Some((success, items_processed, total_items, error, processed_items, partial)) = last_result() {
                                                                        if partial {
                                                                            format!("{}/{} items processed (partial)", items_processed, total_items)
                                                                        } else if success {
                                                                            if total_items > 0 {
                                                                                format!("{}/{} items processed", items_processed, total_items)
                                                                            } else {
                                                                                "No items matched conditions".to_string()
                                                                            }
                                                                        } else {
                                                                            format!("Failed: {}/{} processed - {}", items_processed, total_items, error.unwrap_or_else(|| "Unknown error".to_string()))
                                                                        }
                                                                    } else {
                                                                        String::new()
                                                                    }
                                                                }}
                                                            </p>
                                                            <Show when=move || {
                                                                if let Some((_, items_processed, _, _, processed_items, _)) = last_result() {
                                                                    items_processed > 0 && processed_items.is_some() && !processed_items.as_ref().unwrap().is_empty()
                                                                } else {
                                                                    false
                                                                }
                                                            }>
                                                                <div class="mt-1">
                                                                    <button
                                                                        class="text-xs cursor-pointer hover:opacity-80 transition-opacity font-medium flex items-center gap-1"
                                                                        style="color: var(--text-secondary); background: none; border: none; padding: 0;"
                                                                        on:click=toggle_expanded
                                                                    >
                                                                        <span>{move || {
                                                                            if is_expanded() {
                                                                                "▼ Hide Items"
                                                                            } else {
                                                                                "▶ Show Items"
                                                                            }
                                                                        }}</span>
                                                                        {move || {
                                                                            if let Some((_, items_processed, total_items, _, _, _)) = last_result() {
                                                                                format!("({})", items_processed)
                                                                            } else {
                                                                                String::new()
                                                                            }
                                                                        }}
                                                                    </button>
                                                                    <Show when=move || is_expanded()>
                                                                        <div class="mt-2 p-2 rounded border" style="background-color: var(--bg-tertiary); border-color: var(--border-secondary);">
                                                                            <div class="automation-run-items space-y-1" role="region" aria-label="Processed downloads" tabindex="0">
                                                                                <For
                                                                                    each=move || {
                                                                                        if let Some((_, _, _, _, Some(items), _)) = last_result() {
                                                                                            items.iter().cloned().collect::<Vec<_>>()
                                                                                        } else {
                                                                                            Vec::new()
                                                                                        }
                                                                                    }
                                                                                    key=|item| item.id
                                                                                    children=move |item: ProcessedItem| {
                                                                                        let item_name = item.name.clone();
                                                                                        let item_name_title = item.name.clone();
                                                                                        let item_action = item.action.clone();
                                                                                        let item_success = item.success;
                                                                                        let item_error = item.error.clone().unwrap_or_default();
                                                                                        view! {
                                                                                            <div class="flex items-center justify-between text-xs" style="color: var(--text-secondary);">
                                                                                                <span class="truncate flex-1 mr-2" title={item_name_title}>
                                                                                                    {item_name}
                                                                                                </span>
                                                                                                <div class="flex items-center gap-2 shrink-0">
                                                                                                    <span class="px-1.5 py-0.5 rounded text-xs" style={
                                                                                                        if item_success {
                                                                                                            "background-color: var(--bg-success); color: var(--text-success);"
                                                                                                        } else {
                                                                                                            "background-color: var(--bg-error); color: var(--text-error);"
                                                                                                        }
                                                                                                    }>
                                                                                                        {item_action}
                                                                                                    </span>
                                                                                                    <Show when=move || !item_success>
                                                                                                        <span class="text-xs" style="color: var(--text-error);" title={item_error.clone()}>
                                                                                                            "⚠"
                                                                                                        </span>
                                                                                                    </Show>
                                                                                                </div>
                                                                                            </div>
                                                                                        }
                                                                                    }
                                                                                />
                                                                            </div>
                                                                        </div>
                                                                    </Show>
                                                                </div>
                                                            </Show>
                                                        </div>
                                                    </Show>
                                                </div>
                                            </div>
                                            <div class="flex items-center gap-3 flex-wrap">
                                                {
                                                    let rule_for_switch = rule.clone();
                                                    let rule_enabled = rule.enabled;
                                                    view! {
                                                        <div class="switch-row shrink-0" style="min-height: auto; gap: 0.75rem;">
                                                            <span class="text-xs font-medium" style="color: var(--text-secondary);">
                                                                {if rule_enabled { "On" } else { "Off" }}
                                                            </span>
                                                            <label class="switch" title={if rule_enabled { "Disable rule" } else { "Enable rule" }}>
                                                                <input
                                                                    type="checkbox"
                                                                    role="switch"
                                                                    aria-label="Enable rule"
                                                                    prop:checked=rule_enabled
                                                                    on:click=move |event| {
                                                                        event.prevent_default();
                                                                        if let Some(id) = rule_id {
                                                                            toggle_rule(id, rule_for_switch.enabled, rule_for_switch.clone());
                                                                        }
                                                                    }
                                                                />
                                                                <span class="switch-track" aria-hidden="true">
                                                                    <span class="switch-thumb"></span>
                                                                </span>
                                                            </label>
                                                        </div>
                                                    }
                                                }
                                                <button
                                                    class="px-4 py-2 text-sm font-medium rounded-lg transition-all shrink-0 border hover:opacity-90"
                                                    style="background-color: var(--bg-secondary); color: var(--text-primary); border-color: var(--border-secondary); line-height: 1.5;"
                                                    on:click=move |_| {
                                                        if let Some(id) = rule_id {
                                                            editing_rule_id.set(Some(id));
                                                            show_create_modal.set(true);
                                                        }
                                                    }
                                                >
                                                    "Edit"
                                                </button>
                                                <button
                                                    class="px-4 py-2 text-sm font-medium rounded-lg transition-all shrink-0 border hover:opacity-90 flex items-center gap-2"
                                                    style="background-color: var(--accent-primary); color: var(--text-on-accent); border-color: var(--accent-primary); line-height: 1.5;"
                                                    disabled=move || {
                                                        if let Some(id) = rule_id {
                                                            running_rules.get().contains(&id)
                                                        } else {
                                                            false
                                                        }
                                                    }
                                                    on:click=move |_| {
                                                        #[cfg(feature = "hydrate")]
                                                        if let Some(id) = rule_id {
                                                            if !running_rules.try_update(|rules| rules.insert(id)).unwrap_or(false) {
                                                                return;
                                                            }
                                                            run_feedback.set(None);
                                                            spawn_local(async move {
                                                                let result = automation_request::<RuleRunResult>(
                                                                    &format!("/api/automation/rules/{id}/run"), "POST", None
                                                                ).await;
                                                                let feedback = match result {
                                                                    Ok(result) if result.success && result.total_items == 0 =>
                                                                        (true, "No downloads matched the rule.".to_owned()),
                                                                    Ok(result) if result.success =>
                                                                        (true, format!("Processed {} matching downloads.", result.items_processed)),
                                                                    Ok(result) =>
                                                                        (false, result.error_message.unwrap_or_else(|| "Rule execution failed.".to_owned())),
                                                                    Err(error) => (false, error),
                                                                };
                                                                run_feedback.try_set(Some(feedback));
                                                                if let Ok(logs) = automation_request::<Vec<ExecutionLog>>(
                                                                    &format!("/api/automation/rules/{id}/logs"), "GET", None,
                                                                ).await {
                                                                    rule_logs.try_update(|rule_logs| { rule_logs.insert(id, logs); });
                                                                }
                                                                running_rules.try_update(|rules| rules.remove(&id));
                                                            });
                                                        }
                                                    }
                                                >
                                                    <Show when=move || {
                                                        if let Some(id) = rule_id {
                                                            running_rules.get().contains(&id)
                                                        } else {
                                                            false
                                                        }
                                                    }>
                                                        <LoadingSpinner size=SpinnerSize::Small variant=SpinnerVariant::Default/>
                                                    </Show>
                                                    {move || {
                                                        if let Some(id) = rule_id {
                                                            if running_rules.get().contains(&id) {
                                                                "Running..."
                                                            } else {
                                                                "Run Now"
                                                            }
                                                        } else {
                                                            "Run Now"
                                                        }
                                                    }}
                                                </button>
                                                <button
                                                    class="px-4 py-2 text-sm font-medium rounded-lg transition-all shrink-0 border hover:opacity-90"
                                                    style="background-color: var(--bg-error); color: var(--text-error); border-color: var(--border-error); line-height: 1.5;"
                                                    on:click={
                                                        let rule_name = rule_name_for_delete.clone();
                                                        let confirmation_state_clone = confirmation_state.clone();
                                                        let delete_rule_clone = delete_rule.clone();
                                                        move |_| {
                                                            if let Some(id) = rule_id {
                                                                show_confirmation(
                                                                    confirmation_state_clone.clone(),
                                                                    "Delete Automation Rule".to_string(),
                                                                    format!("Are you sure you want to delete the rule \"{}\"? This action cannot be undone.", rule_name),
                                                                    move || {
                                                                        delete_rule_clone(id);
                                                                    },
                                                                    ConfirmationVariant::Danger,
                                                                    Some("Delete".to_string()),
                                                                    Some("Cancel".to_string()),
                                                                );
                                                            }
                                                        }
                                                    }
                                                >
                                                    "Delete"
                                                </button>
                                            </div>
                                        </div>
                                    </div>
                                }
                            }).collect::<Vec<_>>()
                        }}
                    </div>
                </Show>

                <RuleModal 
                    show=show_create_modal
                    editing_rule_id=editing_rule_id
                    rules=rules
                    preset_data=preset_data
                    on_save=move |warning| {
                        show_create_modal.set(false);
                        editing_rule_id.set(None);
                        preset_data.set(None);
                        fetch_rules();
                        fetch_rule_limit();
                        error.set(warning);
                    }
                />
            </div>
        </div>
    }
}

#[component]
fn RuleModal(
    show: RwSignal<bool>,
    editing_rule_id: RwSignal<Option<i64>>,
    rules: RwSignal<Vec<AutomationRule>>,
    preset_data: RwSignal<Option<(String, u32, String, String, f64, String)>>,
    on_save: impl Fn(Option<String>) + 'static + Send + Sync,
) -> impl IntoView {
    let rule_name = RwSignal::new(String::new());
    let rule_enabled = RwSignal::new(true);
    let trigger_type = RwSignal::new("interval".to_string());
    let cron_expression = RwSignal::new("0 0 * * * *".to_string());
    let interval_minutes = RwSignal::new("60".to_owned());
    let conditions = RwSignal::new(Vec::<(usize, ConditionDraft)>::new());
    let next_condition_id = RwSignal::new(0usize);
    let add_condition = move |draft| {
        let id = next_condition_id.get_untracked();
        next_condition_id.set(id + 1);
        conditions.update(|rows| rows.push((id, draft)));
    };
    let action_type = RwSignal::new("StopSeeding".to_string());
    let usenet = Signal::derive(move || action_type.get() == "DeleteUsenet");
    let saving = RwSignal::new(false);
    let save_error = RwSignal::new(None::<String>);

    Effect::new(move |_| {
        if show.get() {
            conditions.set(Vec::new());
            if let Some(rule_id) = editing_rule_id.get_untracked() {
                if let Some(rule) = rules.get_untracked().iter().find(|r| r.id == Some(rule_id)) {
                    rule_name.set(rule.name.clone());
                    rule_enabled.set(rule.enabled);
                    
                    if let Ok(trigger) = serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(rule.trigger_config.clone()) {
                        if trigger.contains_key("Cron") {
                            trigger_type.set("cron".to_string());
                            if let Some(expr) = trigger.get("Cron").and_then(|v| v.get("expression")).and_then(|v| v.as_str()) {
                                cron_expression.set(expr.to_string());
                            }
                        } else if trigger.contains_key("Interval") {
                            trigger_type.set("interval".to_string());
                            if let Some(mins) = trigger.get("Interval").and_then(|v| v.get("minutes")).and_then(|v| v.as_u64()) {
                                interval_minutes.set(mins.to_string());
                            }
                        }
                    }
                    
                    for condition in &rule.conditions {
                        add_condition(ConditionDraft {
                            kind: condition["type"].as_str().unwrap_or_default().to_owned(),
                            operator: condition["operator"].as_str().unwrap_or_default().to_owned(),
                            value: condition["value"].as_f64().map(|value| value.to_string()).unwrap_or_default(),
                        });
                    }

                    if let Ok(action) = serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(rule.action_config.clone()) {
                        if let Some(at) = action.get("action_type").and_then(|v| v.as_str()) {
                            action_type.set(at.to_string());
                        }
                    }
                }
            } else if let Some((name, minutes, cond_type, cond_op, cond_val, act_type)) = preset_data.get_untracked() {
                // Apply preset values
                rule_name.set(name);
                rule_enabled.set(true);
                trigger_type.set("interval".to_string());
                interval_minutes.set(minutes.to_string());
                add_condition(ConditionDraft {
                    kind: cond_type,
                    operator: cond_op,
                    value: cond_val.to_string(),
                });
                action_type.set(act_type);
                preset_data.set(None); // Clear preset after applying
            } else {
                rule_name.set(String::new());
                rule_enabled.set(true);
                trigger_type.set("interval".to_string());
                cron_expression.set("0 0 * * * *".to_string());
                interval_minutes.set("60".to_owned());
                add_condition(ConditionDraft::default());
                action_type.set("StopSeeding".to_string());
            }
            if conditions.with_untracked(Vec::is_empty) {
                add_condition(ConditionDraft::default());
            }
            save_error.set(None);
        }
    });

    let on_save = Arc::new(on_save);

    let dialog = NodeRef::<leptos::html::Dialog>::new();
    let form_body = NodeRef::<leptos::html::Div>::new();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let is_open = show.get();
        if let Some(dialog) = dialog.get() {
            if is_open && !dialog.open() {
                if let Some(body) = form_body.get_untracked() {
                    body.set_scroll_top(0);
                }
                if let Err(error) = dialog.show_modal() {
                    leptos::logging::error!("Could not open rule editor: {:?}", error);
                    show.set(false);
                }
            } else if !is_open && dialog.open() {
                dialog.close();
            }
        }
    });

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if save_error.with(Option::is_some) {
            if let Some(body) = form_body.get() {
                body.set_scroll_top(0);
            }
        }
    });

    view! {
        <dialog
            node_ref=dialog
            class="automation-rule-dialog rounded-xl border shadow-2xl"
            aria-labelledby="automation-rule-title"
            on:cancel=move |event: leptos::ev::Event| {
                event.prevent_default();
                if !saving.get_untracked() {
                    show.set(false);
                }
            }
        >
                    <div class="flex-shrink-0 px-4 sm:px-6 pt-4 sm:pt-6 pb-3 sm:pb-4 border-b" style="border-color: var(--border-secondary);">
                        <div class="flex items-center justify-between">
                            <div>
                                <h3 id="automation-rule-title" class="text-xl sm:text-2xl font-bold mb-1" style="color: var(--text-primary); line-height: 1.3;">
                                    {move || if editing_rule_id.get().is_some() { "Edit Automation Rule" } else { "Create Automation Rule" }}
                                </h3>
                                <p class="text-xs sm:text-sm" style="color: var(--text-secondary); line-height: 1.5;">

                                </p>
                            </div>
                            <button
                                class="flex items-center justify-center w-7 h-7 sm:w-8 sm:h-8 rounded-lg transition-colors shrink-0 hover:bg-opacity-10"
                                style="color: var(--text-secondary); background-color: var(--bg-secondary);"
                                on:click=move |_| {
                                    if !saving.get() {
                                        show.set(false);
                                    }
                                }
                                title="Close"
                            >
                                <span class="text-xl leading-none">"×"</span>
                            </button>
                        </div>
                    </div>

                    <div
                        node_ref=form_body
                        class="automation-rule-dialog__body px-4 sm:px-6 md:px-8 py-4 sm:py-6 md:py-8"
                        role="region"
                        aria-label="Rule settings"
                        tabindex="0"
                    >
                        <Show when=move || save_error.get().is_some()>
                            <div role="alert" class="mb-6 p-4 rounded-lg border" style="background-color: var(--bg-error); border-color: var(--border-error, #ef4444); color: var(--text-error); line-height: 1.5;">
                                <div class="flex items-start">
                                    <span class="text-lg mr-2">"⚠"</span>
                                    <div class="flex-1">
                                        <p class="font-medium mb-1">"Error"</p>
                                        <p class="text-sm">{move || save_error.get().unwrap_or_default()}</p>
                                    </div>
                                </div>
                            </div>
                        </Show>

                        <div class="space-y-8">
                            <div class="p-6">
                                <div class="mb-5">
                                    <h4 class="text-lg font-bold mb-2" style="color: var(--text-primary); line-height: 1.4;">
                                        "Basic Information"
                                    </h4>
                                    <div class="h-0.5 w-12 rounded-full" style="background-color: var(--accent-primary);"></div>
                                </div>
                                <div class="space-y-6">
                                    <div style="margin-bottom: 1.5rem;">
                                        <label for="automation-rule-name" class="block text-sm font-semibold mb-3" style="color: var(--text-primary); line-height: 1.5;">
                                            "Rule Name"
                                        </label>
                                        <input
                                            type="text"
                                            id="automation-rule-name"
                                            autofocus
                                            maxlength="200"
                                            placeholder="e.g., Stop seeding after 48h"
                                            class="w-full px-4 py-3 rounded-lg border transition-all focus:outline-none focus:ring-2"
                                            style="background-color: var(--bg-tertiary); border-color: var(--border-secondary); color: var(--text-primary); font-size: 0.9375rem; focus:border-color: var(--accent-primary); focus:ring-color: var(--accent-primary); focus:ring-width: 2px;"
                                            prop:value=move || rule_name.get()
                                            on:input=move |ev| rule_name.set(event_target_value(&ev))
                                            disabled=move || saving.get()
                                        />
                                        <p class="text-xs mt-2.5" style="color: var(--text-secondary); line-height: 1.6;">
                                            "Give your rule a descriptive name to easily identify it later"
                                        </p>
                                    </div>

                                    <div class="switch-row py-3 border-t" style="border-color: var(--border-secondary); margin-top: 1.5rem;">
                                        <div class="switch-row-label">
                                            <label for="rule-enabled" class="text-sm font-medium" style="color: var(--text-primary);">
                                                "Enable this rule"
                                            </label>
                                            <p id="rule-enabled-hint" class="switch-row-hint">
                                                "Run on schedule when active"
                                            </p>
                                        </div>
                                        <label class="switch">
                                            <input
                                                type="checkbox"
                                                id="rule-enabled"
                                                aria-label="Enable this rule"
                                                role="switch"
                                                aria-describedby="rule-enabled-hint"
                                                prop:checked=move || rule_enabled.get()
                                                on:change=move |ev| rule_enabled.set(event_target_checked(&ev))
                                                disabled=move || saving.get()
                                            />
                                            <span class="switch-track" aria-hidden="true">
                                                <span class="switch-thumb"></span>
                                            </span>
                                        </label>
                                    </div>
                                </div>
                            </div>

                            <div class="p-6">
                                <div class="mb-5">
                                    <h4 class="text-lg font-bold mb-2" style="color: var(--text-primary); line-height: 1.4;">
                                        "Schedule"
                                    </h4>
                                    <div class="h-0.5 w-12 rounded-full" style="background-color: var(--accent-primary);"></div>
                                    <p class="text-xs mt-3" style="color: var(--text-secondary); line-height: 1.6;">
                                        "Configure when this rule should automatically run and check your torrents"
                                    </p>
                                </div>
                                <div class="space-y-6">
                                    <div style="margin-bottom: 1.5rem;">
                                        <label class="block text-sm font-semibold mb-3" style="color: var(--text-primary); line-height: 1.5;">
                                            "Trigger Type"
                                        </label>
                                        <torbox-select>
                                            <select
                                                class="w-full px-4 py-3 rounded-lg border transition-all"
                                                style="background-color: var(--bg-tertiary); border-color: var(--border-secondary); color: var(--text-primary); font-size: 0.9375rem;"
                                                aria-label="Trigger type"
                                                data-value=move || trigger_type.get()
                                                prop:value=move || trigger_type.get()
                                                on:change=move |ev| trigger_type.set(event_target_value(&ev))
                                                disabled=move || saving.get()
                                            >
                                                <option value="interval" selected=move || trigger_type.get() == "interval">"Interval (minutes)"</option>
                                                <option value="cron" selected=move || trigger_type.get() == "cron">"Cron Expression"</option>
                                            </select>
                                        </torbox-select>
                                    </div>

                                    <Show when=move || trigger_type.get() == "interval">
                                        <div style="margin-top: 1.5rem;">
                                            <label class="block text-sm font-semibold mb-3" style="color: var(--text-primary); line-height: 1.5;">
                                                "Interval (minutes)"
                                            </label>
                                            <input
                                                type="number"
                                                min="30"
                                                class="w-full px-4 py-3 rounded-lg border transition-all"
                                                style="background-color: var(--bg-tertiary); border-color: var(--border-secondary); color: var(--text-primary); font-size: 0.9375rem;"
                                                prop:value=move || interval_minutes.get()
                                                on:input=move |ev| interval_minutes.set(event_target_value(&ev))
                                                disabled=move || saving.get()
                                            />
                                            <p class="text-xs mt-2.5" style="color: var(--text-secondary); line-height: 1.6;">
                                                "How often to check and run this rule (minimum 30 minutes)"
                                            </p>
                                        </div>
                                    </Show>

                                    <Show when=move || trigger_type.get() == "cron">
                                        <div style="margin-top: 1.5rem;">
                                            <label class="block text-sm font-semibold mb-3" style="color: var(--text-primary); line-height: 1.5;">
                                                "Cron Expression"
                                            </label>
                                            <input
                                                type="text"
                                                placeholder="0 0 * * * *"
                                                class="w-full px-4 py-3 rounded-lg border transition-all font-mono text-sm"
                                                style="background-color: var(--bg-tertiary); border-color: var(--border-secondary); color: var(--text-primary);"
                                                prop:value=move || cron_expression.get()
                                                on:input=move |ev| cron_expression.set(event_target_value(&ev))
                                                disabled=move || saving.get()
                                            />
                                            <p class="text-xs mt-2.5" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Format: sec min hour day month day-of-week (e.g., '0 0 * * * *' = every hour at minute 0)"
                                            </p>
                                        </div>
                                    </Show>
                                </div>
                            </div>

                            <div class="p-6">
                                <div class="mb-5">
                                    <h4 class="text-lg font-bold mb-2" style="color: var(--text-primary); line-height: 1.4;">
                                        "Action"
                                    </h4>
                                    <div class="h-0.5 w-12 rounded-full" style="background-color: var(--accent-primary);"></div>
                                    <p class="text-xs mt-3" style="color: var(--text-secondary); line-height: 1.6;">
                                        "The action determines which downloads this rule checks."
                                    </p>
                                </div>
                                <div>
                                    <torbox-select>
                                        <select
                                            aria-label="Action"
                                            data-value=move || action_type.get()
                                            prop:value=move || action_type.get()
                                            class="w-full px-4 py-3 rounded-lg border transition-all"
                                            style="background-color: var(--bg-tertiary); border-color: var(--border-secondary); color: var(--text-primary); font-size: 0.9375rem;"
                                            on:change=move |ev| action_type.set(event_target_value(&ev))
                                            disabled=move || saving.get()
                                        >
                                    <optgroup label="Control">
                                        <option value="StopSeeding" selected=move || action_type.get() == "StopSeeding">"Stop Seeding"</option>
                                        <option value="Stop" selected=move || action_type.get() == "Stop">"Stop"</option>
                                        <option value="Resume" selected=move || action_type.get() == "Resume">"Resume"</option>
                                        <option value="Restart" selected=move || action_type.get() == "Restart">"Restart"</option>
                                        <option value="ForceStart" selected=move || action_type.get() == "ForceStart">"Force Start"</option>
                                        <option value="Reannounce" selected=move || action_type.get() == "Reannounce">"Reannounce"</option>
                                    </optgroup>
                                    <optgroup label="Remove">
                                        <option value="Delete" selected=move || action_type.get() == "Delete">"Delete torrent"</option>
                                        <option value="DeleteUsenet" selected=move || usenet.get()>"Delete Usenet download"</option>
                                    </optgroup>
                                </select>
                                    </torbox-select>
                                    <Show when=move || action_type.get() == "StopSeeding">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Stops seeding for completed/seeding torrents. Use for torrents that have finished downloading."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || action_type.get() == "Stop">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Stops active torrents (downloads or uploads). Use for torrents currently downloading or uploading."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || action_type.get() == "Resume">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Resumes a stopped torrent. Use to restart paused or stopped downloads."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || action_type.get() == "Restart">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Restarts a torrent from the beginning. Use to reset and restart downloads."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || action_type.get() == "ForceStart">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Forces a torrent to start immediately. Use to start queued or stopped torrents."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || action_type.get() == "Reannounce">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Reannounces to tracker. Use for stalled torrents to refresh tracker connection."
                                            </p>
                                        </div>
                                    </Show>
                                    <Show when=move || usenet.get()>
                                        <p class="mt-4 text-xs" style="color: var(--text-secondary);">
                                            "Permanently deletes matching Usenet downloads. Use Age to clean up old downloads, or Inactive to match unfinished downloads that are no longer active."
                                        </p>
                                    </Show>
                                    <Show when=move || action_type.get() == "Delete">
                                        <div class="mt-4 p-3.5 rounded-lg" style="background-color: var(--bg-tertiary); border: 1px solid var(--border-secondary);">
                                            <p class="text-xs" style="color: var(--text-secondary); line-height: 1.6;">
                                                "Permanently deletes the torrent and its files. This action cannot be undone."
                                            </p>
                                        </div>
                                    </Show>
                                </div>
                            </div>
                            <div class="p-6">
                                <div class="mb-5">
                                    <h4 class="text-lg font-bold mb-2">"Conditions"</h4>
                                    <p class="text-xs" style="color: var(--text-secondary);">
                                        "Only items that match every condition will be affected."
                                    </p>
                                </div>
                                <div class="grid gap-4">
                                    <For
                                        each=move || conditions.with(|rows| rows.iter().map(|(id, _)| *id).collect::<Vec<_>>())
                                        key=|id| *id
                                        children=move |id| view! {
                                            <ConditionEditor id=id conditions=conditions saving=saving usenet=usenet/>
                                        }
                                    />
                                    <button
                                        type="button"
                                        class="rounded-lg border px-4 py-2 text-sm"
                                        style="background: var(--bg-tertiary); color: var(--text-primary); border-color: var(--border-primary);"
                                        disabled=move || saving.get() || conditions.with(|rows| rows.len() >= 20)
                                        on:click=move |_| add_condition(if usenet.get_untracked() {
                                            ConditionDraft { kind: "Age".to_owned(), ..ConditionDraft::default() }
                                        } else {
                                            ConditionDraft::default()
                                        })
                                    >
                                        "Add condition"
                                    </button>
                                </div>
                            </div>

                        </div>
                    </div>

                    <div class="flex-shrink-0 px-4 sm:px-6 md:px-8 py-4 sm:py-5 md:py-6 border-t flex flex-row justify-end gap-3 sm:gap-4" style="border-color: var(--border-primary); background-color: var(--bg-secondary);">
                        <button
                            class="px-6 py-3 rounded-lg transition-all font-semibold text-sm"
                            style="background-color: var(--bg-tertiary); color: var(--text-primary); border: 1px solid var(--border-secondary); line-height: 1.5; display: inline-flex !important; align-items: center; justify-content: center; width: auto !important; min-width: 100px; max-width: none !important; flex: 0 0 auto !important;"
                            on:click=move |_| {
                                if !saving.get() {
                                    show.set(false);
                                }
                            }
                            disabled=move || saving.get()
                        >
                            "Cancel"
                        </button>
                        <button
                            class="px-6 py-3 rounded-lg font-semibold transition-all text-sm"
                            style="background-color: var(--accent-primary); color: var(--text-on-accent); line-height: 1.5; display: inline-flex !important; align-items: center; justify-content: center; box-shadow: var(--shadow-md); width: auto !important; min-width: 100px; max-width: none !important; flex: 0 0 auto !important;"
                            on:click={
                                let on_save = on_save.clone();
                                move |_| {
                                    #[cfg(feature = "hydrate")]
                                    {
                                        let payload = conditions.with_untracked(|rows| {
                                            rows.iter().enumerate().map(|(index, (_, row))| {
                                                row.to_payload().ok_or_else(|| format!("Enter a valid number for condition {}.", index + 1))
                                            }).collect::<Result<Vec<_>, _>>()
                                        });
                                        let conditions = match payload {
                                            Ok(payload) => payload,
                                            Err(message) => {
                                                save_error.set(Some(message));
                                                return;
                                            }
                                        };
                                        let trigger_config = if trigger_type.get_untracked() == "cron" {
                                            serde_json::json!({"Cron": {"expression": cron_expression.get_untracked()}})
                                        } else {
                                            let Ok(minutes) = interval_minutes.get_untracked().parse::<u32>() else {
                                                save_error.set(Some("Enter an interval in whole minutes.".to_owned()));
                                                return;
                                            };
                                            serde_json::json!({"Interval": {"minutes": minutes}})
                                        };
                                        let request = CreateRuleRequest {
                                            name: rule_name.get_untracked(),
                                            enabled: Some(rule_enabled.get_untracked()),
                                            trigger_config,
                                            conditions,
                                            action_config: serde_json::json!({
                                                "action_type": action_type.get_untracked(),
                                                "params": null,
                                            }),
                                        };
                                        let id = editing_rule_id.get_untracked();
                                        let on_save = on_save.clone();
                                        saving.set(true);
                                        save_error.set(None);
                                        spawn_local(async move {
                                            let result = save_automation_rule(id, request).await;
                                            saving.set(false);
                                            match result {
                                                Ok(warning) => on_save(warning),
                                                Err(error) => save_error.set(Some(error)),
                                            }
                                        });
                                    }
                                }
                            }
                            disabled=move || saving.get()
                            >
                                {move || if saving.get() { "Saving..." } else { "Save" }}
                            </button>
                        </div>
        </dialog>
    }
}

#[cfg(feature = "hydrate")]
#[derive(serde::Deserialize)]
struct RuleRunResult {
    success: bool,
    items_processed: i32,
    total_items: i32,
    error_message: Option<String>,
}

#[cfg(feature = "hydrate")]
async fn save_automation_rule(id: Option<i64>, request: CreateRuleRequest) -> Result<Option<String>, String> {
    let (url, method) = match id {
        Some(id) => (format!("/api/automation/rules/{id}"), "PUT"),
        None => ("/api/automation/rules".to_owned(), "POST"),
    };
    let body = serde_json::to_string(&request).map_err(|_| "Could not encode the rule.")?;
    let (status, text) = automation_fetch(&url, method, Some(body)).await?;
    if let Some(message) = rule_save_failure_message(status, &text) {
        return Err(message);
    }
    let response = serde_json::from_str::<ApiResponse<AutomationRule>>(&text)
        .map_err(|_| "Invalid server response.")?;
    if response.data.is_none() {
        return Err("The server did not return the saved rule.".to_owned());
    }
    Ok(response.error)
}

#[cfg(feature = "hydrate")]
async fn automation_request<T: serde::de::DeserializeOwned>(
    url: &str,
    method: &str,
    body: Option<String>,
) -> Result<T, String> {
    automation_response::<T>(url, method, body)
        .await?
        .data
        .ok_or_else(|| "The server did not return the requested data.".to_owned())
}

#[cfg(feature = "hydrate")]
async fn automation_fetch(url: &str, method: &str, body: Option<String>) -> Result<(u16, String), String> {
    let window = web_sys::window().ok_or("The browser window is unavailable.")?;
    let api_key = window.local_storage().ok().flatten()
        .and_then(|storage| storage.get_item("api_key").ok().flatten())
        .filter(|key| !key.is_empty())
        .ok_or("Sign in again to manage automation rules.")?;
    let headers = web_sys::Headers::new().map_err(|_| "Could not prepare the request.")?;
    headers.set("Authorization", &format!("Bearer {api_key}"))
        .map_err(|_| "Sign in again to manage automation rules.")?;
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_headers(&headers);
    if let Some(body) = body {
        headers.set("Content-Type", "application/json")
            .map_err(|_| "Could not prepare the request.")?;
        init.set_body(&wasm_bindgen::JsValue::from_str(&body));
    }

    let response = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await.map_err(|_| "Network request failed.")?
        .dyn_into::<web_sys::Response>().map_err(|_| "Invalid server response.")?;
    let text = wasm_bindgen_futures::JsFuture::from(
        response.text().map_err(|_| "Could not read the server response.")?
    ).await.ok().and_then(|text| text.as_string()).unwrap_or_default();
    Ok((response.status(), text))
}

#[cfg(feature = "hydrate")]
async fn automation_response<T: serde::de::DeserializeOwned>(
    url: &str,
    method: &str,
    body: Option<String>,
) -> Result<ApiResponse<T>, String> {
    let (status, text) = automation_fetch(url, method, body).await?;
    if method == "DELETE" && status == 204 {
        return Ok(ApiResponse { success: true, error: None, data: None });
    }
    let payload = serde_json::from_str::<ApiResponse<T>>(&text).ok();
    let fallback = || format!("Request failed (HTTP {status}).");
    match payload {
        Some(payload) if (200..300).contains(&status) && payload.success => Ok(payload),
        Some(payload) => Err(payload.error.unwrap_or_else(fallback)),
        None => Err(fallback()),
    }
}

#[derive(Clone, PartialEq)]
struct ConditionDraft {
    kind: String,
    operator: String,
    value: String,
}

impl Default for ConditionDraft {
    fn default() -> Self {
        Self {
            kind: "SeedingTime".to_owned(),
            operator: "GreaterThan".to_owned(),
            value: "24".to_owned(),
        }
    }
}

impl ConditionDraft {
    fn to_payload(&self) -> Option<serde_json::Value> {
        let value = self.value.trim().parse::<f64>().ok().filter(|value| value.is_finite())?;
        Some(serde_json::json!({
            "type": self.kind,
            "operator": self.operator,
            "value": value,
        }))
    }
}

type ConditionOptions = &'static [(&'static str, &'static str)];

const CONDITION_GROUPS: &[(&str, ConditionOptions)] = &[
    ("Time-Based", &[
        ("SeedingTime", "Seeding Time (hours)"),
        ("StalledTime", "Stalled Time (hours)"),
        ("Age", "Age (hours)"),
        ("ExpiresAt", "Expires At (hours remaining)"),
        ("ETA", "ETA (hours)"),
    ]),
    ("Performance", &[
        ("SeedingRatio", "Seeding Ratio"),
        ("DownloadSpeed", "Download Speed (bytes/sec)"),
        ("UploadSpeed", "Upload Speed (bytes/sec)"),
        ("Progress", "Progress (0–1)"),
        ("Availability", "Availability (0-1)"),
    ]),
    ("Network", &[
        ("Seeds", "Seeds (count)"),
        ("Peers", "Peers (count)"),
    ]),
    ("Size & Data", &[
        ("FileSize", "File Size (GiB)"),
        ("TotalUploaded", "Total Uploaded (GiB)"),
        ("TotalDownloaded", "Total Downloaded (GiB)"),
    ]),
    ("Status", &[
        ("DownloadState", "Download State"),
        ("Inactive", "Inactive"),
        ("DownloadFinished", "Download Finished"),
        ("Cached", "Cached"),
        ("DownloadPresent", "Download Present"),
    ]),
    ("Properties", &[
        ("Private", "Private"),
        ("LongTermSeeding", "Long Term Seeding"),
        ("SeedTorrent", "Seed Torrent"),
        ("TorrentFile", "Has Torrent File"),
        ("AllowZipped", "Allow Zipped"),
        ("HasMagnet", "Has Magnet Link"),
    ]),
];

fn usenet_condition(value: &str) -> bool {
    matches!(value, "Age" | "Inactive" | "DownloadFinished" | "Cached" |
        "DownloadPresent" | "DownloadSpeed" | "FileSize" | "Progress" |
        "ETA" | "ExpiresAt")
}

const CONDITION_OPERATORS: ConditionOptions = &[
    ("GreaterThan", "Greater than (>)"),
    ("LessThan", "Less than (<)"),
    ("GreaterThanOrEqual", "Greater than or equal (≥)"),
    ("LessThanOrEqual", "Less than or equal (≤)"),
    ("Equal", "Equal (=)"),
];

#[component]
fn ConditionEditor(
    id: usize,
    conditions: RwSignal<Vec<(usize, ConditionDraft)>>,
    saving: RwSignal<bool>,
    usenet: Signal<bool>,
) -> impl IntoView {
    let draft = Memo::new(move |_| conditions.with(|rows| {
        rows.iter().find(|(row_id, _)| *row_id == id).map(|(_, row)| row.clone())
    }));
    let set_field = move |field: fn(&mut ConditionDraft) -> &mut String, value| {
        conditions.update(|rows| {
            if let Some((_, row)) = rows.iter_mut().find(|(row_id, _)| *row_id == id) {
                *field(row) = value;
            }
        });
    };
    let kind_value = move || draft.with(|row| row.as_ref().map(|row| row.kind.clone()).unwrap_or_default());
    let operator_value = move || draft.with(|row| row.as_ref().map(|row| row.operator.clone()).unwrap_or_default());
    let field_style = "background: var(--bg-tertiary); border-color: var(--border-primary); color: var(--text-primary);";
    view! {
        <fieldset class="grid gap-3 rounded-lg border p-3" style="min-width: 0; border-color: var(--border-primary);">
            <legend class="px-2 text-sm">
                {move || conditions.with(|rows| rows.iter().position(|(row_id, _)| *row_id == id)
                    .map(|index| format!("Condition {}", index + 1)).unwrap_or_default())}
            </legend>
            <div class="grid gap-1 text-sm">
                <span>"Condition type"</span>
                <torbox-select>
                    <select
                        aria-label="Condition type"
                        data-value=kind_value
                        prop:value=kind_value
                        class="w-full rounded-lg border px-3 py-2"
                        style=field_style
                        disabled=move || saving.get()
                        on:change=move |ev| set_field(|row| &mut row.kind, event_target_value(&ev))
                    >
                        {CONDITION_GROUPS.iter().map(|&(group, options)| view! {
                            <optgroup label=group>
                                {options.iter().map(|&(value, label)| view! {
                                    <option value=value disabled=move || usenet.get() && !usenet_condition(value) selected=move || draft.with(|row| row.as_ref().is_some_and(|row| row.kind == value))>
                                        {label}
                                    </option>
                                }).collect_view()}
                            </optgroup>
                        }).collect_view()}
                    </select>
                </torbox-select>
            </div>
            <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div class="grid gap-1 text-sm">
                    <span>"Operator"</span>
                    <torbox-select>
                        <select
                            aria-label="Operator"
                            data-value=operator_value
                            prop:value=operator_value
                            class="w-full rounded-lg border px-3 py-2"
                            style=field_style
                            disabled=move || saving.get()
                            on:change=move |ev| set_field(|row| &mut row.operator, event_target_value(&ev))
                        >
                            {CONDITION_OPERATORS.iter().map(|&(value, label)| view! {
                                <option value=value selected=move || draft.with(|row| row.as_ref().is_some_and(|row| row.operator == value))>
                                    {label}
                                </option>
                            }).collect_view()}
                        </select>
                    </torbox-select>
                </div>
                <label class="grid gap-1 text-sm">
                    "Value"
                    <input
                        aria-label="Value"
                        type="number"
                        step="any"
                        class="w-full rounded-lg border px-3 py-2"
                        style=field_style
                        value=move || draft.with(|row| row.as_ref().map(|row| row.value.clone()).unwrap_or_default())
                        on:input=move |ev| set_field(|row| &mut row.value, event_target_value(&ev))
                        disabled=move || saving.get()
                    />
                </label>
            </div>
            <Show when=move || usenet.get() && draft.with(|row| row.as_ref().is_some_and(|row| !usenet_condition(&row.kind)))>
                <p class="text-xs" style="color: var(--accent-warning);">"Choose a condition available for Usenet downloads."</p>
            </Show>
            <p class="text-xs" style="color: var(--text-secondary);">
                {move || draft.with(|row| match row.as_ref().map(|row| row.kind.as_str()) {
                    Some("DownloadState") => "Use Equal with 0 for downloading, 1 for uploading, 2 for stopped, or 3 for cached.",
                    Some("Inactive" | "DownloadFinished" | "Cached" | "Private" | "LongTermSeeding" |
                         "SeedTorrent" | "DownloadPresent" | "TorrentFile" | "AllowZipped" | "HasMagnet") =>
                        "Use Equal with 1 for yes or 0 for no.",
                    _ => "",
                })}
            </p>
            <button
                type="button"
                class="justify-self-start rounded-lg border px-3 py-2 text-sm"
                style=field_style
                disabled=move || saving.get() || conditions.with(|rows| rows.len() <= 1)
                on:click=move |_| conditions.update(|rows| rows.retain(|(row_id, _)| *row_id != id))
            >
                "Remove condition"
            </button>
        </fieldset>
    }
}
