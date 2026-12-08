//! The phone PWA, embedded in the binary so deploying bauded deploys the
//! frontend. Plain HTML/CSS/JS in ../web — no build step.

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

use crate::manager::Shared;

macro_rules! asset {
    ($path:literal, $mime:literal) => {
        get(|| async {
            (
                [
                    (CONTENT_TYPE, $mime),
                    // network-first; the service worker provides offline
                    (CACHE_CONTROL, "no-cache"),
                ],
                include_bytes!(concat!("../web/", $path)).as_slice(),
            )
                .into_response()
        })
    };
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/", asset!("index.html", "text/html; charset=utf-8"))
        .route(
            "/app.js",
            asset!("app.js", "text/javascript; charset=utf-8"),
        )
        // The removal view model and its controller. index.html loads both
        // ahead of app.js, which constructs the controller at boot.
        .route(
            "/removal.js",
            asset!("removal.js", "text/javascript; charset=utf-8"),
        )
        .route(
            "/removal-controller.js",
            asset!("removal-controller.js", "text/javascript; charset=utf-8"),
        )
        .route("/style.css", asset!("style.css", "text/css; charset=utf-8"))
        .route("/sw.js", asset!("sw.js", "text/javascript; charset=utf-8"))
        .route(
            "/manifest.webmanifest",
            asset!("manifest.webmanifest", "application/manifest+json"),
        )
        .route("/icon.svg", asset!("icon.svg", "image/svg+xml"))
        .route("/icon-192.png", asset!("icon-192.png", "image/png"))
        .route("/icon-512.png", asset!("icon-512.png", "image/png"))
        .route(
            "/apple-touch-icon.png",
            asset!("apple-touch-icon.png", "image/png"),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::manager::Manager;

    /// The isolation a `Manager` needs before it may be built in a test: a
    /// synthetic root every resolved path is pinned inside, and a literal
    /// workspace identity under it. The asset routes read no state, but the
    /// router is typed over `Shared`, so one has to exist.
    struct WebScope {
        /// Fields drop in declaration order, so the identity is restored while
        /// its own root is still installed, and the root directory is removed
        /// only after both redirects are restored.
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
        _root: baude_core::testing::FixtureRoot,
    }

    /// `web::router` with a state, as `api::router` mounts it.
    fn app(label: &str) -> (WebScope, Router) {
        let root = baude_core::testing::FixtureRoot::new(&format!("bauded-web-{label}"));
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some(label.to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let scope = WebScope {
            _identity: identity,
            _redirect: redirect,
            _root: root,
        };
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        (scope, super::router().with_state(state))
    }

    /// One served asset: status, content type and body as text.
    async fn fetch(app: &Router, path: &str) -> (StatusCode, String, String) {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|value| value.to_str().unwrap().to_string())
            .unwrap_or_default();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            content_type,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    #[tokio::test]
    async fn removal_assets_are_served_in_load_order() {
        let (_scope, app) = app("assets-load-order");

        for path in ["/removal.js", "/removal-controller.js"] {
            let (status, content_type, body) = fetch(&app, path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert!(
                content_type.starts_with("text/javascript"),
                "{path} served as {content_type:?}"
            );
            assert!(!body.is_empty(), "{path} served an empty body");
        }

        // The page loads the view model, then the controller, then the app
        // that constructs it. A later script cannot see an earlier one's
        // global if the order is anything else.
        let (status, _, page) = fetch(&app, "/").await;
        assert_eq!(status, StatusCode::OK);
        let position = |script: &str| {
            let tag = format!("<script src=\"{script}\"></script>");
            page.find(&tag)
                .unwrap_or_else(|| panic!("the served page has no {tag}"))
        };
        let removal = position("/removal.js");
        let controller = position("/removal-controller.js");
        let app_js = position("/app.js");
        assert!(
            removal < controller,
            "removal.js must precede the controller"
        );
        assert!(controller < app_js, "the controller must precede app.js");
    }

    /// The PWA words a removed default and a recheck the way the TUI does:
    /// the served view model carries core's text for each, so the two
    /// clients cannot drift apart (review 24 iteration 2 WR-01).
    #[tokio::test]
    async fn removal_script_carries_the_shared_default_wording() {
        use baude_core::removal::{
            PRIMARY_SUPPRESSED_HEADING, PRIMARY_SUPPRESSED_NOTE, RECHECK_NOTICE,
            RECHECK_NOW_DEFAULT_NOTICE, RECHECK_NO_LONGER_DEFAULT_NOTICE,
        };
        let (_scope, app) = app("shared-default-wording");
        let (status, _, script) = fetch(&app, "/removal.js").await;
        assert_eq!(status, StatusCode::OK);
        for words in [
            PRIMARY_SUPPRESSED_HEADING,
            PRIMARY_SUPPRESSED_NOTE,
            RECHECK_NOTICE,
            RECHECK_NOW_DEFAULT_NOTICE,
            RECHECK_NO_LONGER_DEFAULT_NOTICE,
        ] {
            assert!(
                script.contains(&format!("\"{words}\"")),
                "/removal.js does not say {words:?}"
            );
        }
    }

    /// Every `src` of a `<script>` tag in the served page, in page order.
    fn script_sources(page: &str) -> Vec<String> {
        let open = "<script src=\"";
        let mut sources = Vec::new();
        let mut rest = page;
        while let Some(start) = rest.find(open) {
            let after = &rest[start + open.len()..];
            let end = after
                .find('"')
                .expect("a script tag's src attribute is closed");
            sources.push(after[..end].to_string());
            rest = &after[end..];
        }
        sources
    }

    #[tokio::test]
    async fn service_worker_shell_matches_served_assets() {
        let (_scope, app) = app("service-worker-shell");

        let (status, content_type, worker) = fetch(&app, "/sw.js").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            content_type.starts_with("text/javascript"),
            "/sw.js served as {content_type:?}"
        );
        // A new cache name is what makes an installed page drop the shell it
        // cached before, which labelled every migrated repository left as it
        // was, even one the migration demoted.
        assert!(
            worker.contains("\"baude-v13\""),
            "cache name is not baude-v13"
        );
        assert!(
            !worker.contains("baude-v12"),
            "the old cache name is still served"
        );

        let (status, _, page) = fetch(&app, "/").await;
        assert_eq!(status, StatusCode::OK);
        let scripts = script_sources(&page);
        for expected in ["/removal.js", "/removal-controller.js", "/app.js"] {
            assert!(
                scripts.iter().any(|script| script == expected),
                "the served page does not load {expected}; it loads {scripts:?}"
            );
        }
        for script in &scripts {
            // The page asks for it, so the router has to answer for it...
            let (status, _, body) = fetch(&app, script).await;
            assert_eq!(status, StatusCode::OK, "{script}");
            assert!(!body.is_empty(), "{script} served an empty body");
            // ...and the worker has to cache it with the rest of the shell,
            // or an offline page pairs one script with a stale sibling.
            assert!(
                worker.contains(&format!("\"{script}\"")),
                "{script} is loaded by the page but missing from the worker's shell"
            );
        }
    }
}
