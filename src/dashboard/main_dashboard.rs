use leptos::prelude::*;
use crate::dashboard::{DashboardHeader, DashboardContext};
use crate::dashboard::tabs::{OverviewTab, UsersTab, ThemesTab, AutomationsTab};
use crate::themes::ThemeManager;

#[component]
pub fn MainDashboard() -> impl IntoView {
    let context = DashboardContext::new();
    provide_context(context.clone());
    
    let theme_manager = ThemeManager::new();
    provide_context(theme_manager.clone());
    
    let context = use_context::<DashboardContext>()
        .expect("DashboardContext should be provided");
    
    #[cfg(target_arch = "wasm32")]
    leptos_use::use_event_listener(leptos_use::use_window(), leptos::ev::storage, |event: leptos::ev::StorageEvent| {
        if event.key().is_none_or(|key| key == "api_key") {
            if let Some(window) = web_sys::window() {
                let _ = window.location().reload();
            }
        }
    });

    let active_tab = context.active_tab;

    view! {
        <div class="min-h-screen" style="background-color: var(--bg-primary);">
            <DashboardHeader/>
            
            <main class="p-4 sm:p-5 md:p-6">
                <div class="max-w-7xl mx-auto w-full">
                    <Show when=move || active_tab.get() == "overview">
                        <OverviewTab/>
                    </Show>
                    
                    <Show when=move || active_tab.get() == "user">
                        <UsersTab/>
                    </Show>
                    
                    <Show when=move || active_tab.get() == "themes">
                        <ThemesTab/>
                    </Show>
                    
                    <Show when=move || active_tab.get() == "automations">
                        <AutomationsTab/>
                    </Show>
                </div>
            </main>
        </div>
    }
}