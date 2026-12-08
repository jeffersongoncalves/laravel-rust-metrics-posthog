//! PostHog web analytics through HogQL for Laravel for Rust, with its credentials stored in the
//! database (the personal API key encrypted). Only `$pageview` events count as traffic.

use std::collections::BTreeMap;
use std::fmt;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::client::{self, PendingRequest};
use laravel_rust_settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The `metrics-posthog` settings group. Empty values fall back to the `POSTHOG_*` env vars
/// read by [`MetricsPostHogServiceProvider`] (the PHP migration seeds them from there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostHogSettings {
    /// Personal API key (`phx_...`) with the `query:read` scope. Stored encrypted.
    /// `POSTHOG_PERSONAL_API_KEY`.
    pub personal_api_key: String,
    /// Numeric project id. `POSTHOG_PROJECT_ID`.
    pub project_id: String,
    /// `https://us.posthog.com`, `https://eu.posthog.com` or self-hosted. `POSTHOG_HOST`.
    pub host: String,
}

impl Default for PostHogSettings {
    fn default() -> Self {
        Self {
            personal_api_key: String::new(),
            project_id: String::new(),
            host: "https://us.posthog.com".into(),
        }
    }
}

impl Settings for PostHogSettings {
    const GROUP: &'static str = "metrics-posthog";
    const ENCRYPTED: &'static [&'static str] = &["personal_api_key"];
}

/// A failed call.
#[derive(Debug)]
pub enum PostHogError {
    MissingApiKey,
    MissingProjectId,
    /// HTTP 401.
    InvalidApiKey,
    /// HTTP 403.
    Forbidden,
    /// HTTP 429.
    RateLimited,
    Api {
        status: u16,
        message: String,
    },
    /// A property name, day count or limit was rejected before querying.
    InvalidArgument(String),
    Http(client::Error),
}

impl fmt::Display for PostHogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingApiKey => f.write_str("PostHog personal API key is not configured."),
            Self::MissingProjectId => f.write_str("PostHog project id is not configured."),
            Self::InvalidApiKey => f.write_str(
                "PostHog rejected the personal API key. Check the key and the host (US or EU cloud).",
            ),
            Self::Forbidden => f.write_str(
                "The personal API key cannot query this project. It needs the \"query:read\" scope and access to the project.",
            ),
            Self::RateLimited => f.write_str("PostHog query rate limit exceeded. Try again later."),
            Self::Api { status, message } => write!(f, "PostHog API error ({status}): {message}"),
            Self::InvalidArgument(message) => f.write_str(message),
            Self::Http(error) => write!(f, "PostHog request failed: {error}"),
        }
    }
}

impl std::error::Error for PostHogError {}

pub type Result<T> = std::result::Result<T, PostHogError>;

/// A numeric value as PHP casts it: numbers as-is, numeric strings parsed, anything else `None`.
#[must_use]
pub fn cast(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn columns(response: &Value) -> Vec<String> {
    response["columns"]
        .as_array()
        .map(|columns| {
            columns
                .iter()
                .map(|c| c.as_str().map_or_else(|| c.to_string(), str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn label(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Named columns of the first row of a HogQL response.
#[must_use]
pub fn first_row(response: &Value) -> BTreeMap<String, Option<f64>> {
    let row = &response["results"][0];
    columns(response)
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, cast(&row[i])))
        .collect()
}

/// One breakdown/timeseries row: the first column is the label, the others are metrics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatsRow {
    pub label: String,
    pub metrics: BTreeMap<String, Option<f64>>,
}

impl StatsRow {
    /// Every row of a HogQL response.
    #[must_use]
    pub fn collection(response: &Value) -> Vec<Self> {
        let columns = columns(response);
        response["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .map(|values| Self {
                label: values.first().map(label).unwrap_or_default(),
                metrics: columns
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, name)| (name.clone(), values.get(i).and_then(cast)))
                    .collect(),
            })
            .collect()
    }

    #[must_use]
    pub fn metric(&self, name: &str) -> Option<f64> {
        self.metrics.get(name).copied().flatten()
    }

    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn visitors(&self) -> i64 {
        self.metric("visitors").unwrap_or(0.0) as i64
    }

    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn pageviews(&self) -> i64 {
        self.metric("pageviews").unwrap_or(0.0) as i64
    }
}

/// Totals: `visitors`, `pageviews`, `visits`, `bounce_rate`, `visit_duration`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AggregateStats {
    pub metrics: BTreeMap<String, Option<f64>>,
}

#[allow(clippy::cast_possible_truncation)]
impl AggregateStats {
    #[must_use]
    pub fn get(&self, metric: &str) -> Option<f64> {
        self.metrics.get(metric).copied().flatten()
    }

    #[must_use]
    pub fn visitors(&self) -> i64 {
        self.get("visitors").unwrap_or(0.0) as i64
    }

    #[must_use]
    pub fn visits(&self) -> i64 {
        self.get("visits").unwrap_or(0.0) as i64
    }

    #[must_use]
    pub fn pageviews(&self) -> i64 {
        self.get("pageviews").unwrap_or(0.0) as i64
    }

    /// Percentage (0..100).
    #[must_use]
    pub fn bounce_rate(&self) -> f64 {
        self.get("bounce_rate").unwrap_or(0.0)
    }

    /// Average session duration in seconds.
    #[must_use]
    pub fn visit_duration(&self) -> f64 {
        self.get("visit_duration").unwrap_or(0.0)
    }
}

fn positive(value: u32) -> Result<u32> {
    if value < 1 {
        return Err(PostHogError::InvalidArgument(
            "Expected a positive number of days/rows.".into(),
        ));
    }
    Ok(value)
}

/// PostHog HogQL client.
#[derive(Debug, Clone, Default)]
pub struct PostHog {
    settings: PostHogSettings,
}

#[allow(clippy::missing_errors_doc)]
impl PostHog {
    #[must_use]
    pub fn new(settings: PostHogSettings) -> Self {
        Self { settings }
    }

    /// A client from the stored settings, empty values filled from the `POSTHOG_*` env vars.
    ///
    /// # Errors
    ///
    /// When the settings can't be read or decrypted.
    pub async fn from_settings() -> laravel::Result<Self> {
        let mut settings = laravel_rust_settings::get::<PostHogSettings>().await?;
        if let Some(env) = laravel::config::config().get::<PostHogSettings>() {
            for (value, fallback) in [
                (&mut settings.personal_api_key, &env.personal_api_key),
                (&mut settings.project_id, &env.project_id),
                (&mut settings.host, &env.host),
            ] {
                if value.is_empty() {
                    value.clone_from(fallback);
                }
            }
        }
        Ok(Self::new(settings))
    }

    #[must_use]
    pub fn settings(&self) -> &PostHogSettings {
        &self.settings
    }

    /// Raw HogQL query: `{results, columns, ...}`.
    pub async fn query(&self, hogql: &str) -> Result<Value> {
        if self.settings.personal_api_key.is_empty() {
            return Err(PostHogError::MissingApiKey);
        }
        if self.settings.project_id.is_empty() {
            return Err(PostHogError::MissingProjectId);
        }
        let url = format!(
            "{}/api/projects/{}/query/",
            self.settings.host.trim_end_matches('/'),
            encode(&self.settings.project_id)
        );
        let response = PendingRequest::new()
            .accept_json()
            .token(&self.settings.personal_api_key)
            .post(url)
            .json(json!({"query": {"kind": "HogQLQuery", "query": hogql}}))
            .send()
            .await
            .map_err(PostHogError::Http)?;
        let status = response.status().as_u16();
        let data: Value = response.json().unwrap_or(Value::Null);
        match status {
            401 => return Err(PostHogError::InvalidApiKey),
            403 => return Err(PostHogError::Forbidden),
            429 => return Err(PostHogError::RateLimited),
            _ => {}
        }
        if response.failed() {
            let message = match &data["detail"] {
                Value::Null => response.text().into_owned(),
                Value::String(detail) => detail.clone(),
                other => other.to_string(),
            };
            return Err(PostHogError::Api { status, message });
        }
        Ok(if data.is_object() { data } else { json!({}) })
    }

    /// Totals over the last `days` days.
    pub async fn aggregate(&self, days: u32) -> Result<AggregateStats> {
        let days = positive(days)?;
        let mut metrics = first_row(&self.query(&format!(
            "SELECT count(DISTINCT person_id) AS visitors, count() AS pageviews FROM events WHERE event = '$pageview' AND timestamp >= now() - INTERVAL {days} DAY"
        )).await?);
        let sessions = first_row(&self.query(&format!(
            "SELECT count() AS visits, countIf($is_bounce) * 100 / greatest(count(), 1) AS bounce_rate, ifNull(avg($session_duration), 0) AS visit_duration FROM sessions WHERE $start_timestamp >= now() - INTERVAL {days} DAY"
        )).await?);
        for (key, value) in sessions {
            metrics.entry(key).or_insert(value);
        }
        Ok(AggregateStats { metrics })
    }

    /// Daily buckets over the last `days` days (including today); labels are `Y-m-d`.
    pub async fn timeseries(&self, days: u32) -> Result<Vec<StatsRow>> {
        let since = positive(days)? - 1;
        Ok(StatsRow::collection(&self.query(&format!(
            "SELECT toDate(timestamp) AS day, count(DISTINCT person_id) AS visitors, count() AS pageviews FROM events WHERE event = '$pageview' AND timestamp >= toStartOfDay(now()) - INTERVAL {since} DAY GROUP BY day ORDER BY day"
        )).await?))
    }

    /// Top values of an event property (e.g. `$pathname`), ordered by visitors.
    pub async fn breakdown(&self, property: &str, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        let name = property.strip_prefix('$').unwrap_or(property);
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(PostHogError::InvalidArgument(format!(
                "Invalid PostHog property name [{property}]."
            )));
        }
        let days = positive(days)?;
        let limit = positive(limit)?;
        Ok(StatsRow::collection(&self.query(&format!(
            "SELECT properties.{property} AS label, count(DISTINCT person_id) AS visitors, count() AS pageviews FROM events WHERE event = '$pageview' AND timestamp >= now() - INTERVAL {days} DAY GROUP BY label ORDER BY visitors DESC LIMIT {limit}"
        )).await?))
    }

    pub async fn pages(&self, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        self.breakdown("$pathname", days, limit).await
    }

    pub async fn sources(&self, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        self.breakdown("$referring_domain", days, limit).await
    }

    pub async fn countries(&self, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        self.breakdown("$geoip_country_name", days, limit).await
    }

    pub async fn browsers(&self, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        self.breakdown("$browser", days, limit).await
    }

    pub async fn devices(&self, days: u32, limit: u32) -> Result<Vec<StatsRow>> {
        self.breakdown("$device_type", days, limit).await
    }

    /// Distinct people with any event in the last 5 minutes.
    #[allow(clippy::cast_possible_truncation)]
    pub async fn realtime_visitors(&self) -> Result<i64> {
        let row = first_row(
            &self
                .query("SELECT count(DISTINCT person_id) AS visitors FROM events WHERE timestamp >= now() - INTERVAL 5 MINUTE")
                .await?,
        );
        Ok(row.get("visitors").copied().flatten().unwrap_or(0.0) as i64)
    }
}

/// `rawurlencode`.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Reads the `POSTHOG_*` env vars as the fallback for empty settings.
pub struct MetricsPostHogServiceProvider;

impl ServiceProvider for MetricsPostHogServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        let defaults = PostHogSettings::default();
        config.set(PostHogSettings {
            personal_api_key: env.get("POSTHOG_PERSONAL_API_KEY").unwrap_or_default(),
            project_id: env.get("POSTHOG_PROJECT_ID").unwrap_or_default(),
            host: env.get("POSTHOG_HOST").unwrap_or(defaults.host),
        });
    }

    fn register(&self, _app: &mut Registrar) {}
}
