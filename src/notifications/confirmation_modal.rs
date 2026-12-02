use leptos::prelude::*;
use leptos::logging::log;
use std::sync::Arc;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

pub type ConfirmationCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct ConfirmationModalState {
    pub is_open: bool,
    pub title: String,
    pub message: String,
    pub confirm_text: String,
    pub cancel_text: String,
    pub variant: ConfirmationVariant,
    pub on_confirm: Option<ConfirmationCallback>,
}

impl Default for ConfirmationModalState {
    fn default() -> Self {
        Self {
            is_open: false,
            title: String::new(),
            message: String::new(),
            confirm_text: "Confirm".to_string(),
            cancel_text: "Cancel".to_string(),
            variant: ConfirmationVariant::Danger,
            on_confirm: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConfirmationVariant {
    Danger,
    Warning,
    Info,
}

impl ConfirmationVariant {
    pub fn button_color(&self) -> &'static str {
        match self {
            ConfirmationVariant::Danger => "var(--error)",
            ConfirmationVariant::Warning => "var(--warning)",
            ConfirmationVariant::Info => "var(--info)",
        }
    }

    pub fn button_hover_color(&self) -> &'static str {
        match self {
            ConfirmationVariant::Danger => "#dc2626",
            ConfirmationVariant::Warning => "#d97706",
            ConfirmationVariant::Info => "#2563eb",
        }
    }
}

#[component]
pub fn ConfirmationModal() -> impl IntoView {
    let state = use_context::<RwSignal<ConfirmationModalState>>()
        .unwrap_or_else(|| {
            log!("ConfirmationModalState not found in ConfirmationModal, using fallback");
            RwSignal::new(ConfirmationModalState::default())
        });

    let dialog = NodeRef::<leptos::html::Dialog>::new();
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        let is_open = state.with(|state| state.is_open);
        if let Some(dialog) = dialog.get() {
            if is_open && !dialog.open() {
                if let Err(error) = dialog.show_modal() {
                    log!("Could not open confirmation dialog: {:?}", error);
                    state.update(|state| {
                        state.is_open = false;
                        state.on_confirm = None;
                    });
                }
            } else if !is_open && dialog.open() {
                dialog.close();
            }
        }
    });

    let close_modal = move |_| {
        state.update(|s| {
            s.is_open = false;
            s.on_confirm = None;
        });
    };

    let handle_confirm = move |_| {
        let callback = state.try_update(|state| {
            state.is_open = false;
            state.on_confirm.take()
        }).flatten();
        if let Some(callback) = callback {
            callback();
        }
    };

    view! {
        <dialog
            node_ref=dialog
            class="confirmation-dialog rounded-xl border shadow-2xl"
            aria-labelledby="confirmation-title"
            aria-describedby="confirmation-message"
            on:cancel=move |event: leptos::ev::Event| {
                event.prevent_default();
                state.update(|state| {
                    state.is_open = false;
                    state.on_confirm = None;
                });
            }
        >
                    <div class="p-6">
                        <div class="mb-4">
                            <h3
                                id="confirmation-title"
                                class="text-xl font-semibold mb-2"
                                style="color: var(--text-primary);"
                            >
                                {move || state.get().title}
                            </h3>
                            <p
                                id="confirmation-message"
                                class="text-sm"
                                style="color: var(--text-secondary); line-height: 1.6;"
                            >
                                {move || state.get().message}
                            </p>
                        </div>
                        <div class="flex gap-3 justify-end">
                            <button
                                type="button"
                                class="px-4 py-2 rounded-lg transition-colors font-medium text-sm"
                                style="background-color: var(--bg-tertiary); color: var(--text-primary); border: 1px solid var(--border-secondary);"
                                autofocus
                                on:click=close_modal
                            >
                                {move || state.get().cancel_text}
                            </button>
                            <button
                                type="button"
                                class="px-4 py-2 rounded-lg transition-colors font-medium text-sm text-white"
                                style=move || format!(
                                    "background-color: {};",
                                    state.get().variant.button_color()
                                )
                                on:click=handle_confirm
                                on:mouseenter=move |ev| {
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let variant = state.get().variant.clone();
                                        let hover_color = variant.button_hover_color();
                                        ev.target()
                                            .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
                                            .map(|el| el.set_attribute("style", &format!("background-color: {};", hover_color)).ok());
                                    }
                                }
                                on:mouseleave=move |ev| {
                                    #[cfg(target_arch = "wasm32")]
                                    {
                                        let variant = state.get().variant.clone();
                                        let color = variant.button_color();
                                        ev.target()
                                            .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
                                            .map(|el| el.set_attribute("style", &format!("background-color: {};", color)).ok());
                                    }
                                }
                            >
                                {move || state.get().confirm_text}
                            </button>
                        </div>
                    </div>
        </dialog>
    }
}

