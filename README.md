![Laravel Rust Metrics PostHog](banners/laravel-rust-metrics-posthog.png)

# Laravel Rust Metrics PostHog

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-metrics-posthog?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-metrics-posthog/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-metrics-posthog/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-metrics-posthog/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-metrics-posthog?style=flat-square)](LICENSE.md)

[PostHog](https://posthog.com) web analytics for [Laravel for Rust](https://laravel.com/rust), through HogQL: visitors, visits, pageviews, bounce rate, visit duration, daily timeseries, breakdowns by any event property and realtime visitors. Same shape as the other metrics crates. Only `$pageview` events count as traffic.

The credentials are stored in the database with [laravel-rust-settings](https://github.com/jeffersongoncalves/laravel-rust-settings), in the same rows as the PHP package (group `metrics-posthog`, personal API key encrypted with your `APP_KEY`).

Rust port of [jeffersongoncalves/laravel-metrics-posthog](https://github.com/jeffersongoncalves/laravel-metrics-posthog).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
jeffersongoncalves-laravel-rust-metrics-posthog = "0.1"
jeffersongoncalves-laravel-rust-settings = "0.1"
```

```rust
use laravel_rust_metrics_posthog::MetricsPostHogServiceProvider;
use laravel_rust_settings::SettingsServiceProvider;

providers.add(SettingsServiceProvider);
providers.add(MetricsPostHogServiceProvider);
```

## Configuration

| Setting | Env fallback | Default |
|---|---|---|
| `personal_api_key` (encrypted) | `POSTHOG_PERSONAL_API_KEY` | |
| `project_id` | `POSTHOG_PROJECT_ID` | |
| `host` | `POSTHOG_HOST` | `https://us.posthog.com` |

The personal API key (`phx_...`) needs the `query:read` scope. Use `https://eu.posthog.com` for the EU cloud. An empty setting uses its env var, like the PHP settings migration that seeds them from `.env`. Change them with `laravel_rust_settings::save(&PostHogSettings { .. })`.

## Usage

```rust
use laravel_rust_metrics_posthog::PostHog;

let posthog = PostHog::from_settings().await?;

let stats = posthog.aggregate(30).await?;
stats.visitors(); stats.visits(); stats.pageviews(); stats.bounce_rate(); stats.visit_duration();

let days = posthog.timeseries(30).await?; // labels are Y-m-d
let pages = posthog.pages(7, 10).await?;  // Vec<StatsRow>
pages[0].label; pages[0].visitors();

posthog.breakdown("$os", 30, 20).await?;
posthog.realtime_visitors().await?;
posthog.query("SELECT count() FROM events").await?; // raw HogQL
```

Breakdowns: `pages`, `sources`, `countries`, `browsers`, `devices`, or `breakdown(property, days, limit)` for any property name (`[$A-Za-z0-9_]`).

## Errors

Calls return `Result<T, PostHogError>`: `MissingApiKey`, `MissingProjectId`, `InvalidApiKey` (401), `Forbidden` (403), `RateLimited` (429), `Api { status, message }`, `InvalidArgument` and `Http`.

## Testing

```bash
cargo test
```

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
