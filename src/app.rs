use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    StaticSegment,
};

use crate::landing_page::LandingPage;
use crate::dashboard::MainDashboard;
use crate::stream_page::StreamPage;
use crate::notifications::{NotificationContext, NotificationContainer, ConfirmationModal, ConfirmationModalState};

#[cfg(feature = "ssr")]
fn rybbit_analytics_scripts() -> impl IntoView {
    let site_id = std::env::var("RYBBIT_SITE_ID").unwrap_or_default();
    let site_id = site_id.trim();
    let script_src = std::env::var("RYBBIT_SCRIPT_SRC").unwrap_or_default();
    let script_src = script_src.trim();
    if site_id.is_empty() || script_src.is_empty() {
        return view! {}.into_any();
    }
    let script_src = script_src.to_string();

    let src_json = serde_json::to_string(&script_src).unwrap_or_default();
    let id_json = serde_json::to_string(site_id).unwrap_or_default();
    let boot = format!(
        "(function(){{try{{if([\"/stream\",\"/stream/\"].includes(window.location.pathname))return;window.__TBC_RYBBIT__=1;var el=document.createElement(\"script\");el.src={src_json};el.defer=true;el.setAttribute(\"data-site-id\",{id_json});document.head.appendChild(el);}}catch(e){{}}}})();",
        src_json = src_json,
        id_json = id_json,
    );

    view! {
        <script id="tbc-rybbit-boot" type="text/javascript">
            {boot}
        </script>
    }
    .into_any()
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="referrer" content="no-referrer"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                
                <meta name="description" content="Alternative TorBox UI for downloads, streaming, search, and automation rules."/>
                <meta name="keywords" content="torbox, download manager, usenet, streaming, rust, web app"/>
                <meta name="author" content="Torbox Companion"/>
                <meta name="robots" content="index, follow"/>
                <meta name="language" content="en"/>
                
                <meta property="og:title" content="Torbox Companion"/>
                <meta property="og:description" content="Alternative TorBox UI for downloads, streaming, search, and automation rules."/>
                <meta property="og:type" content="website"/>
                <meta property="og:image" content="/favicon-192x192.png"/>
                <meta property="og:image:width" content="192"/>
                <meta property="og:image:height" content="192"/>
                <meta property="og:site_name" content="Torbox Companion"/>
                <meta property="og:locale" content="en_US"/>
                
                <meta name="twitter:card" content="summary"/>
                <meta name="twitter:title" content="Torbox Companion"/>
                <meta name="twitter:description" content="Alternative TorBox UI for downloads, streaming, search, and automation rules."/>
                <meta name="twitter:image" content="/favicon-192x192.png"/>
                
                <meta name="theme-color" content="#1e293b"/>
                <meta name="msapplication-TileColor" content="#1e293b"/>
                <meta name="msapplication-TileImage" content="/favicon-192x192.png"/>
                <meta name="apple-mobile-web-app-capable" content="yes"/>
                <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent"/>
                <meta name="apple-mobile-web-app-title" content="Torbox Companion"/>
                
                <link rel="icon" type="image/x-icon" href="/favicon.ico"/>
                <link rel="icon" type="image/png" sizes="16x16" href="/favicon-16x16.png"/>
                <link rel="icon" type="image/png" sizes="32x32" href="/favicon-32x32.png"/>
                <link rel="icon" type="image/png" sizes="48x48" href="/favicon-48x48.png"/>
                <link rel="icon" type="image/png" sizes="64x64" href="/favicon-64x64.png"/>
                <link rel="icon" type="image/png" sizes="96x96" href="/favicon-96x96.png"/>
                <link rel="icon" type="image/png" sizes="128x128" href="/favicon-128x128.png"/>
                <link rel="icon" type="image/png" sizes="192x192" href="/favicon-192x192.png"/>
                <link rel="icon" type="image/png" sizes="256x256" href="/favicon-256x256.png"/>
                <link rel="apple-touch-icon" sizes="180x180" href="/apple-touch-icon.png"/>
                <link rel="manifest" href="/site.webmanifest"/>
                
                <script type="application/ld+json">
                {r#"
                {
                    "@context": "https://schema.org",
                    "@type": "WebApplication",
                    "name": "Torbox Companion",
                    "description": "Alternative TorBox UI for downloads, streaming, search, and automation rules.",
                    "applicationCategory": "UtilityApplication",
                    "operatingSystem": "Web Browser",
                    "offers": {
                        "@type": "Offer",
                        "price": "0",
                        "priceCurrency": "USD"
                    },
                    "author": {
                        "@type": "Organization",
                        "name": "Torbox Companion"
                    },
                    "inLanguage": "en",
                    "isAccessibleForFree": true,
                    "browserRequirements": "Requires JavaScript. Requires HTML5.",
                    "softwareVersion": "0.1.0"
                }
                "#}
                </script>
                
                <AutoReload options=options.clone() />
                <HydrationScripts options/>
                <script src="/select-control.js" defer></script>
                <MetaTags/>
                {#[cfg(feature = "ssr")]
                { rybbit_analytics_scripts() }}
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    
    let notification_context = NotificationContext::new();
    provide_context(notification_context.clone());
    provide_context(RwSignal::new(ConfirmationModalState::default()));

    view! {
        <Stylesheet id="leptos" href="/pkg/torbox-companion.css"/>
        <Title text="Torbox Companion"/>

        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=LandingPage/>
                    <Route path=StaticSegment("dashboard") view=MainDashboard/>
                    <Route path=StaticSegment("stream") view=StreamPage/>
                </Routes>
            </main>
        </Router>
        
        <NotificationContainer/>
        <ConfirmationModal />
    }
}
