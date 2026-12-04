use leptos::prelude::*;
use leptos::task::spawn_local;
#[cfg(target_arch = "wasm32")]
use web_sys;
use crate::api::{TorboxClient, CreateTorrentRequest, CreateUsenetDownloadRequest, CreateWebDownloadRequest};
use crate::dashboard::components::loading_spinner::{LoadingSpinner, SpinnerSize, SpinnerVariant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UploadType {
    Torrents,
    NZB,
    WebLinks,
}

#[component]
pub fn UploadComponent() -> impl IntoView {
    let is_collapsed = RwSignal::new(true);
    let upload_type = RwSignal::new(UploadType::Torrents);
    let torrent_links = RwSignal::new(String::new());
    let nzb_links = RwSignal::new(String::new());
    let web_links = RwSignal::new(String::new());
    
    let is_uploading = RwSignal::new(false);
    let upload_progress = RwSignal::new(0);
    let upload_total = RwSignal::new(0);
    
    let seeding = RwSignal::new(1i32);
    let allow_zip = RwSignal::new(false);
    let as_queued = RwSignal::new(false);
    let add_only_if_cached = RwSignal::new(false);
    
    let torrent_files = UploadFiles::new_local(Vec::new());
    let nzb_files = UploadFiles::new_local(Vec::new());
    let upload_errors = RwSignal::new(Vec::<(String, String)>::new());
    
    let toggle_collapse = move |_| {
        is_collapsed.update(|c| *c = !*c);
    };
    
    let process_uploads = move || {
        #[cfg(target_arch = "wasm32")]
        {
            if is_uploading.get_untracked() {
                return;
            }
            let kind = upload_type.get_untracked();
            let (field, selected) = match kind {
                UploadType::Torrents => (torrent_links, Some(torrent_files)),
                UploadType::NZB => (nzb_links, Some(nzb_files)),
                UploadType::WebLinks => (web_links, None),
            };
            let original_links = field.get_untracked();
            let links: Vec<_> = original_links.lines().map(str::trim).filter(|link| !link.is_empty()).map(str::to_owned).collect();
            let files = selected.map(|files| files.get_untracked()).unwrap_or_default();
            if links.is_empty() && files.is_empty() {
                return;
            }
            let api_key = web_sys::window().and_then(|window| window.local_storage().ok().flatten())
                .and_then(|storage| storage.get_item("api_key").ok().flatten())
                .filter(|key| !key.is_empty());
            let Some(api_key) = api_key else {
                upload_errors.set(vec![("Upload".to_owned(), "Sign in again to upload downloads.".to_owned())]);
                return;
            };
            let seed = seeding.get_untracked();
            let zip = allow_zip.get_untracked();
            let queued = as_queued.get_untracked();
            let cached = add_only_if_cached.get_untracked();
            is_uploading.set(true);
            upload_progress.set(0);
            upload_total.set((links.len() + files.len()) as i32);
            upload_errors.set(Vec::new());
            spawn_local(async move {
                let client = TorboxClient::new(api_key);
                let mut failed_links = Vec::new();
                let mut failed_files = Vec::new();
                let mut errors = Vec::new();
                let items = links.into_iter().map(|link| (Some(link), None))
                    .chain(files.into_iter().map(|file| (None, Some(file))));
                for (index, (link, file)) in items.enumerate() {
                    let label = link.clone().or_else(|| file.as_ref().map(|file| file.name())).unwrap_or_default();
                    let result = async {
                        let part = if let Some(file) = &file {
                            let buffer = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await
                                .map_err(|_| crate::api::ApiError::ValidationError)?;
                            let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                            Some(reqwest::multipart::Part::bytes(bytes).file_name(file.name()))
                        } else {
                            None
                        };
                        match kind {
                            UploadType::Torrents => client.async_create_torrent_multipart(CreateTorrentRequest {
                                file: None, magnet: link.clone(), seed: Some(seed), allow_zip: Some(zip),
                                name: None, as_queued: Some(queued), add_only_if_cached: Some(cached),
                            }, part).await,
                            UploadType::NZB => client.async_create_usenet_download_multipart(CreateUsenetDownloadRequest {
                                file: None, link: link.clone(), name: None, password: None, post_processing: None,
                                as_queued: Some(queued), add_only_if_cached: Some(cached),
                            }, part).await,
                            UploadType::WebLinks => client.async_create_web_download(CreateWebDownloadRequest {
                                name: None, password: None,
                                link: link.clone().ok_or(crate::api::ApiError::ValidationError)?,
                                as_queued: Some(queued), add_only_if_cached: Some(cached),
                            }).await,
                        }
                    }.await;
                    if let Err(error) = result {
                        if let Some(link) = link { failed_links.push(link); }
                        if let Some(file) = file { failed_files.push(file); }
                        errors.push((label, crate::api::format_api_error(&error)));
                    }
                    upload_progress.try_set((index + 1) as i32);
                }
                if field.try_get_untracked().as_deref() == Some(original_links.as_str()) {
                    field.try_set(failed_links.join("\n"));
                }
                if let Some(selected) = selected {
                    selected.try_set(failed_files);
                }
                upload_errors.try_set(errors);
                is_uploading.try_set(false);
            });
        }
    };

    let has_uploads = move || match upload_type.get() {
        UploadType::Torrents => torrent_files.with(|files| !files.is_empty()) || !torrent_links.with(|links| links.trim().is_empty()),
        UploadType::NZB => nzb_files.with(|files| !files.is_empty()) || !nzb_links.with(|links| links.trim().is_empty()),
        UploadType::WebLinks => !web_links.with(|links| links.trim().is_empty()),
    };

    view! {
        <div class="w-full mb-4 sm:mb-6" style="position: relative; z-index: 5;">
            <div class="rounded-xl border" style="background-color: var(--bg-card); border-color: var(--border-secondary); box-shadow: 0 2px 8px rgba(0, 0, 0, 0.1);">
                <div class="px-2 sm:px-4 py-2">
                    <button
                        type="button"
                        class="w-full flex items-center justify-between gap-4 px-2 rounded-lg transition-colors chart-toggle"
                        on:click=toggle_collapse
                        aria-expanded=move || !is_collapsed.get()
                        aria-label="Toggle upload panel"
                    >
                        <div class="min-w-0 text-left">
                            <h3 class="text-base lg:text-lg font-semibold" style="color: var(--text-primary);">
                                "Upload"
                            </h3>
                            <Show when=move || is_collapsed.get()>
                                <p class="text-xs sm:text-sm mt-1" style="color: var(--text-secondary);">
                                    "Torrents, NZB, and web links"
                                </p>
                            </Show>
                        </div>
                        <span
                            class="icon-btn"
                            style={move || if is_collapsed.get() {
                                "pointer-events: none; transform: rotate(0deg);"
                            } else {
                                "pointer-events: none; transform: rotate(180deg);"
                            }}
                            aria-hidden="true"
                        >
                            "▼"
                        </span>
                    </button>
                </div>
                
                <Show when=move || !is_collapsed.get()>
                    <div class="px-4 pb-4 border-t" style="border-color: var(--border-secondary);">
                        <div class="pt-4 flex flex-col gap-4">
                            <div class="flex items-center gap-2 sm:gap-3 w-full flex-wrap">
                                <span class="text-xs sm:text-sm font-medium shrink-0" style="color: var(--text-secondary);">"Type:"</span>
                                <div class="flex gap-0.5 rounded-lg" style="background-color: var(--bg-secondary); border: 1px solid var(--border-secondary);">
                                    <button
                                        class="px-2.5 sm:px-4 py-1.5 sm:py-2 text-xs sm:text-sm font-medium transition-all min-h-[36px] sm:min-h-0"
                                        style=move || {
                                            let is_active = upload_type.get() == UploadType::Torrents;
                                            if is_active { "background-color: var(--accent-primary); color: white; border-radius: 0.5rem 0 0 0.5rem;" } else { "background-color: transparent; color: var(--text-secondary); border-radius: 0.5rem 0 0 0.5rem;" }
                                        }
                                        on:click=move |_| {
                                            upload_type.set(UploadType::Torrents);
                                            upload_errors.set(Vec::new());
                                        }
                                    >
                                        "Torrents"
                                    </button>
                                    <button
                                        class="px-2.5 sm:px-4 py-1.5 sm:py-2 text-xs sm:text-sm font-medium transition-all min-h-[36px] sm:min-h-0"
                                        style=move || {
                                            let is_active = upload_type.get() == UploadType::NZB;
                                            if is_active { "background-color: var(--accent-primary); color: white;" } else { "background-color: transparent; color: var(--text-secondary);" }
                                        }
                                        on:click=move |_| {
                                            upload_type.set(UploadType::NZB);
                                            upload_errors.set(Vec::new());
                                        }
                                    >
                                        "NZB"
                                    </button>
                                    <button
                                        class="px-2.5 sm:px-4 py-1.5 sm:py-2 text-xs sm:text-sm font-medium transition-all min-h-[36px] sm:min-h-0"
                                        style=move || {
                                            let is_active = upload_type.get() == UploadType::WebLinks;
                                            if is_active { "background-color: var(--accent-primary); color: white; border-radius: 0 0.5rem 0.5rem 0;" } else { "background-color: transparent; color: var(--text-secondary); border-radius: 0 0.5rem 0.5rem 0;" }
                                        }
                                        on:click=move |_| {
                                            upload_type.set(UploadType::WebLinks);
                                            upload_errors.set(Vec::new());
                                        }
                                    >
                                        "Web Links"
                                    </button>
                                </div>
                            </div>
                            
                            {move || {
                                let upload_type_val = upload_type.get();
                                match upload_type_val {
                                    UploadType::Torrents => view! {
                                        <div class="flex flex-col gap-4">
                                            <UploadFilePicker extension=".torrent" files=torrent_files busy=is_uploading/>
                                            <div class="flex flex-col gap-2">
                                                <label class="text-sm font-medium" style="color: var(--text-primary);">"Or paste magnet links (one per line):"</label>
                                                <textarea
                                                    class="w-full px-4 py-3 rounded-lg border transition-all text-sm resize-y min-h-[100px]"
                                                    style="background-color: var(--bg-secondary); border-color: var(--border-primary); color: var(--text-primary);"
                                                    prop:value=move || torrent_links.get()
                                                    on:input=move |ev| torrent_links.set(event_target_value(&ev))
                                                    placeholder="magnet:?xt=urn:btih:..."
                                                ></textarea>
                                            </div>
                                            
                                            <div class="flex flex-col gap-2 mt-4">
                                                <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || allow_zip.get()
                                                        on:change=move |ev| allow_zip.set(event_target_checked(&ev))
                                                        class="form-checkbox h-4 w-4"
                                                        style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                    />
                                                    "Allow ZIP compression"
                                                </label>
                                                <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || as_queued.get()
                                                        on:change=move |ev| as_queued.set(event_target_checked(&ev))
                                                        class="form-checkbox h-4 w-4"
                                                        style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                    />
                                                    "Add as queued"
                                                </label>
                                                <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || add_only_if_cached.get()
                                                        on:change=move |ev| add_only_if_cached.set(event_target_checked(&ev))
                                                        class="form-checkbox h-4 w-4"
                                                        style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                    />
                                                    "Add only if cached"
                                                </label>
                                                <div class="grid gap-2 text-sm" style="color: var(--text-primary);">
                                                    <label for="seeding">"Seeding"</label>
                                                    <torbox-select>
                                                        <select
                                                            id="seeding"
                                                            aria-label="Seeding"
                                                            class="px-2 py-1 rounded-md text-sm border"
                                                            style="background-color: var(--bg-secondary); border-color: var(--border-primary); color: var(--text-primary);"
                                                            data-value=move || seeding.get().to_string()
                                                            prop:value=move || seeding.get().to_string()
                                                            on:change=move |ev| {
                                                                if let Ok(value) = event_target_value(&ev).parse::<i32>() {
                                                                    seeding.set(value);
                                                                }
                                                            }
                                                        >
                                                            <option value="1">"Automatic"</option>
                                                            <option value="2">"Seed"</option>
                                                            <option value="3">"Don’t seed"</option>
                                                        </select>
                                                    </torbox-select>
                                                </div>
                                            </div>
                                        </div>
                                }.into_any(),
                                UploadType::NZB => view! {
                                    <div class="flex flex-col gap-4">
                                            <UploadFilePicker extension=".nzb" files=nzb_files busy=is_uploading/>
                                            <div class="flex flex-col gap-2">
                                            <label class="text-sm font-medium" style="color: var(--text-primary);">"Or paste NZB links (one per line):"</label>
                                            <textarea
                                                class="w-full px-4 py-3 rounded-lg border transition-all text-sm resize-y min-h-[100px]"
                                                style="background-color: var(--bg-secondary); border-color: var(--border-primary); color: var(--text-primary);"
                                                prop:value=move || nzb_links.get()
                                                on:input=move |ev| nzb_links.set(event_target_value(&ev))
                                                placeholder="https://example.com/file.nzb"
                                            ></textarea>
                                        </div>
                                        
                                        <div class="flex flex-col gap-2 mt-4">
                                            <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || as_queued.get()
                                                    on:change=move |ev| as_queued.set(event_target_checked(&ev))
                                                    class="form-checkbox h-4 w-4"
                                                    style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                />
                                                "Add as queued"
                                            </label>
                                            <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || add_only_if_cached.get()
                                                    on:change=move |ev| add_only_if_cached.set(event_target_checked(&ev))
                                                    class="form-checkbox h-4 w-4"
                                                    style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                />
                                                "Add only if cached"
                                            </label>
                                        </div>
                                    </div>
                                }.into_any(),
                                UploadType::WebLinks => view! {
                                    <div class="flex flex-col gap-4">
                                        <div class="flex flex-col gap-2">
                                            <label class="text-sm font-medium" style="color: var(--text-primary);">"Web Links (one per line)"</label>
                                            <textarea
                                                class="w-full px-4 py-3 rounded-lg border transition-all text-sm resize-y min-h-[100px]"
                                                style="background-color: var(--bg-secondary); border-color: var(--border-primary); color: var(--text-primary);"
                                                prop:value=move || web_links.get()
                                                on:input=move |ev| web_links.set(event_target_value(&ev))
                                                placeholder="https://example.com/file.zip"
                                            ></textarea>
                                        </div>
                                        
                                        <div class="flex flex-col gap-2 mt-4">
                                            <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || as_queued.get()
                                                    on:change=move |ev| as_queued.set(event_target_checked(&ev))
                                                    class="form-checkbox h-4 w-4"
                                                    style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                />
                                                "Add as queued"
                                            </label>
                                            <label class="flex items-center gap-3 text-sm" style="color: var(--text-primary);">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || add_only_if_cached.get()
                                                    on:change=move |ev| add_only_if_cached.set(event_target_checked(&ev))
                                                    class="form-checkbox h-4 w-4"
                                                    style="color: var(--accent-primary); background-color: var(--bg-secondary); border-color: var(--border-primary);"
                                                />
                                                "Add only if cached"
                                            </label>
                                        </div>
                                    </div>
                                }.into_any()
                                }
                            }}
                            
                            <Show when=move || !upload_errors.get().is_empty()>
                                <div class="rounded-lg border p-3 mb-4" style="background-color: rgba(248, 113, 113, 0.1); border-color: rgba(248, 113, 113, 0.3);">
                                    <div class="flex items-center gap-2 mb-2">
                                        <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" style="color: #f87171;">
                                            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 8v4m0 4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"></path>
                                        </svg>
                                        <span class="text-sm font-semibold" style="color: #f87171;">"Upload Errors"</span>
                                    </div>
                                    <div class="flex flex-col gap-2">
                                        <For
                                            each=move || upload_errors.get()
                                            key=|(link, _)| link.clone()
                                            children=move |(link, error)| {
                                                view! {
                                                    <div class="text-xs" style="color: var(--text-secondary);">
                                                        <span class="font-medium" style="color: var(--text-primary);">{link}</span>
                                                        <span class="ml-2">{error}</span>
                                                    </div>
                                                }
                                            }
                                        />
                                    </div>
                                </div>
                            </Show>
                            
                            <div class="flex items-center justify-between gap-4 pt-2">
                                <Show when=move || is_uploading.get()>
                                    <div class="flex items-center gap-2 text-sm" style="color: var(--text-secondary);">
                                        <LoadingSpinner size=SpinnerSize::Small variant=SpinnerVariant::Default/>
                                        <span>{move || format!("Processing {} of {}", upload_progress.get(), upload_total.get())}</span>
                                    </div>
                                </Show>
                                <div class="flex-1"></div>
                                <button
                                    class="px-5 sm:px-6 py-2.5 sm:py-3 rounded-lg transition-all font-medium flex items-center justify-center gap-2 disabled:opacity-50 disabled:cursor-not-allowed shrink-0"
                                    style="background-color: var(--accent-primary); color: white; min-width: 100px;"
                                    on:click=move |_| process_uploads()
                                    disabled=move || is_uploading.get() || !has_uploads()
                                >
                                    <Show when=move || is_uploading.get()>
                                        <LoadingSpinner size=SpinnerSize::Small variant=SpinnerVariant::Default/>
                                    </Show>
                                    {move || if is_uploading.get() { "Uploading..." } else { "Upload" }.to_string()}
                                </button>
                            </div>
                        </div>
                    </div>
                </Show>
            </div>
        </div>
    }
}


type UploadFiles = RwSignal<Vec<leptos::web_sys::File>, LocalStorage>;

#[component]
fn UploadFilePicker(extension: &'static str, files: UploadFiles, busy: RwSignal<bool>) -> impl IntoView {
    let input = NodeRef::<leptos::html::Input>::new();
    let dragging = RwSignal::new(false);
    let invalid_selection = RwSignal::new(false);
    #[cfg(target_arch = "wasm32")]
    let pick = move |list: web_sys::FileList| {
        let chosen: Vec<_> = (0..list.length()).filter_map(|index| list.get(index)).collect();
        let count = chosen.len();
        let accepted: Vec<_> = chosen.into_iter().filter(|file| file.name().to_ascii_lowercase().ends_with(extension)).collect();
        invalid_selection.set(accepted.len() != count);
        if !accepted.is_empty() {
            files.update(|files| files.extend(accepted));
        }
    };
    view! {
        <div
            class="border-2 border-dashed rounded-lg p-4"
            style=move || if dragging.get() {
                "border-color: var(--accent-primary);"
            } else {
                "border-color: var(--border-primary);"
            }
            on:dragover=move |event: leptos::ev::DragEvent| {
                event.prevent_default();
                if !busy.get_untracked() { dragging.set(true); }
            }
            on:dragleave=move |_| dragging.set(false)
            on:drop=move |event: leptos::ev::DragEvent| {
                event.prevent_default();
                dragging.set(false);
                #[cfg(target_arch = "wasm32")]
                if !busy.get_untracked() {
                    if let Some(list) = event.data_transfer().and_then(|data| data.files()) {
                        pick(list);
                    }
                }
            }
        >
            <input
                type="file"
                node_ref=input
                aria-label=format!("{} files", extension)
                accept=extension
                multiple
                hidden
                disabled=move || busy.get()
                on:change=move |_| {
                    #[cfg(target_arch = "wasm32")]
                    if let Some(input) = input.get_untracked() {
                        if let Some(list) = input.files() { pick(list); }
                        input.set_value("");
                    }
                }
            />
            <div class="flex flex-wrap items-center justify-between gap-3">
                <p class="text-sm">{format!("Drop {} files here", extension)}</p>
                <button type="button" class="toolbar-btn" disabled=move || busy.get() on:click=move |_| {
                    #[cfg(target_arch = "wasm32")]
                    if let Some(input) = input.get_untracked() { input.click(); }
                }>"Browse files"</button>
            </div>
            <Show when=move || invalid_selection.get()>
                <p role="alert" class="mt-2 text-sm" style="color: var(--error);">
                    {format!("Only {} files can be added here.", extension)}
                </p>
            </Show>
            <Show when=move || files.with(|files| !files.is_empty())>
                <ul class="mt-3 text-sm" style="overflow-wrap: anywhere;">
                    {move || files.with(|files| files.iter().map(|file| view! { <li>{file.name()}</li> }).collect_view())}
                </ul>
                <button type="button" class="toolbar-btn mt-2" disabled=move || busy.get()
                    on:click=move |_| files.set(Vec::new())
                >"Clear files"</button>
            </Show>
        </div>
    }
}
