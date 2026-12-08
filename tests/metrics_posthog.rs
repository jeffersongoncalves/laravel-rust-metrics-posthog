use laravel::config::Env;
use laravel::http::client;
use laravel::testing::prelude::*;
use laravel_rust_metrics_posthog::{PostHog, PostHogError, PostHogSettings, StatsRow};
use serde_json::{Value, json};

fn posthog() -> PostHog {
    PostHog::new(PostHogSettings {
        personal_api_key: "phx_key".into(),
        project_id: "42".into(),
        ..PostHogSettings::default()
    })
}

fn app() -> Application {
    Application::configure()
        .replace_env(Env::default())
        .create()
}

#[test]
fn parses_rows() {
    let rows = StatsRow::collection(&json!({
        "columns": ["label", "visitors", "pageviews"],
        "results": [["/", 10, "12"], [null, "x", 1.5]]
    }));
    assert_eq!(rows[0].label, "/");
    assert_eq!(rows[0].pageviews(), 12);
    assert_eq!(rows[1].label, "");
    assert_eq!(rows[1].metric("visitors"), None);
    assert_eq!(rows[1].metric("pageviews"), Some(1.5));
}

#[tokio::test]
async fn aggregate_merges_traffic_and_sessions() {
    app()
        .scope(async || {
            let http = client::fake().with(
                "*",
                json!({"columns": ["visitors", "pageviews"], "results": [[5, 9]]}),
            );
            let p = posthog();
            let stats = p.aggregate(7).await.unwrap();
            assert_eq!(stats.visitors(), 5);
            assert_eq!(stats.pageviews(), 9);

            let sent = http.sent();
            assert_eq!(sent.len(), 2);
            assert!(sent[0].url().ends_with("/api/projects/42/query/"));
            assert_eq!(sent[0].header("authorization"), Some("Bearer phx_key"));
            let body = sent[0].json::<Value>().unwrap();
            assert_eq!(body["query"]["kind"], "HogQLQuery");
            assert!(
                body["query"]["query"]
                    .as_str()
                    .unwrap()
                    .contains("INTERVAL 7 DAY")
            );
            let sessions = sent[1].json::<Value>().unwrap();
            assert!(
                sessions["query"]["query"]
                    .as_str()
                    .unwrap()
                    .contains("FROM sessions")
            );
        })
        .await;
}

#[tokio::test]
async fn breakdown_validates_and_reports_errors() {
    app()
        .scope(async || {
            let http = client::fake().with(
                "*",
                json!({"columns": ["label", "visitors", "pageviews"], "results": [["/blog", 3, 4]]}),
            );
            let rows = posthog().pages(30, 10).await.unwrap();
            assert_eq!(rows[0].label, "/blog");
            let body = http.sent()[0].json::<Value>().unwrap();
            assert!(body["query"]["query"].as_str().unwrap().contains("properties.$pathname"));
            assert!(body["query"]["query"].as_str().unwrap().ends_with("LIMIT 10"));

            assert!(matches!(
                posthog().breakdown("x; DROP", 30, 10).await,
                Err(PostHogError::InvalidArgument(_))
            ));
            assert!(matches!(
                posthog().aggregate(0).await,
                Err(PostHogError::InvalidArgument(_))
            ));

            let _http = client::fake().with("*", client::response().status(403).json(json!({})));
            assert!(matches!(posthog().realtime_visitors().await, Err(PostHogError::Forbidden)));

            let _http = client::fake().with(
                "*",
                client::response().status(400).json(json!({"detail": "bad query"})),
            );
            let error = posthog().query("SELECT").await.unwrap_err();
            assert_eq!(error.to_string(), "PostHog API error (400): bad query");

            assert!(matches!(
                PostHog::default().query("SELECT 1").await,
                Err(PostHogError::MissingApiKey)
            ));
        })
        .await;
}
