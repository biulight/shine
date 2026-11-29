use super::parse_release_tag;
use super::{AuthMode, GITHUB_LATEST_RELEASE_URL, GITHUB_PREVIEW_RELEASE_URL, ReleaseChannel};
use crate::version;
use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use semver::Version;
use serde::Deserialize;
use std::error::Error;
use std::fmt;
use std::path::Path;
use std::time::Duration;

/// Maximum size of a compressed release archive downloaded by self-upgrade.
pub(super) const MAX_RELEASE_ASSET_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub(super) struct GithubRelease {
    pub(super) tag_name: String,
    #[serde(default)]
    pub(super) body: String,
    pub(super) assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct GithubReleaseAsset {
    pub(super) name: String,
    pub(super) browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GithubApiError {
    channel: ReleaseChannel,
    status: reqwest::StatusCode,
    message: String,
    rate_limit: GithubRateLimit,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GithubRateLimit {
    remaining: Option<String>,
    reset: Option<u64>,
    resource: Option<String>,
    retry_after: Option<String>,
}

impl fmt::Display for GithubApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_github_api_error(
            self.channel,
            self.status,
            &self.message,
            &self.rate_limit,
        ))
    }
}

impl Error for GithubApiError {}

pub(super) fn current_auth_mode() -> AuthMode {
    auth_mode_from_vars(|name| std::env::var(name).ok())
}

fn auth_mode_from_vars(var: impl FnMut(&str) -> Option<String>) -> AuthMode {
    if github_auth_token_from_vars(var).is_some() {
        AuthMode::Token
    } else {
        AuthMode::Anonymous
    }
}

pub(super) async fn fetch_latest_release_for_version_check(
    cache_path: &Path,
    now_secs: u64,
) -> Result<GithubRelease> {
    let auth_mode = current_auth_mode();
    match fetch_release(ReleaseChannel::Stable).await {
        Ok(release) => Ok(release),
        Err(err) => {
            if let Some(reset) = rate_limit_reset_from_error(&err, now_secs) {
                super::store_rate_limit_cache_if_possible(cache_path, reset, auth_mode).await;
            }
            Err(err)
        }
    }
}

pub(super) async fn fetch_release(channel: ReleaseChannel) -> Result<GithubRelease> {
    let url = match channel {
        ReleaseChannel::Stable => GITHUB_LATEST_RELEASE_URL,
        ReleaseChannel::Preview => GITHUB_PREVIEW_RELEASE_URL,
    };
    let client = github_client()?;
    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("failed to query GitHub {} release", channel.as_str()))?;

    if !response.status().is_success() {
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.text().await.unwrap_or_default();
        return Err(anyhow!(GithubApiError::from_response(
            channel, status, &headers, &body
        )));
    }

    response.json::<GithubRelease>().await.with_context(|| {
        format!(
            "failed to decode GitHub {} release response",
            channel.as_str()
        )
    })
}

const GITHUB_RELEASES: &str = "https://github.com/biulight/shine/releases";

pub(super) fn tagged_asset_url(tag: &str, filename: &str) -> String {
    format!("{GITHUB_RELEASES}/download/{tag}/{filename}")
}

pub(super) async fn stable_upgrade_release() -> Result<(Version, Option<GithubRelease>)> {
    resolve_stable_upgrade(
        &format!("{GITHUB_RELEASES}/latest"),
        fetch_release(ReleaseChannel::Stable),
    )
    .await
}

async fn resolve_stable_upgrade(
    latest_url: &str,
    api: impl Future<Output = Result<GithubRelease>>,
) -> Result<(Version, Option<GithubRelease>)> {
    match stable_redirect_version(latest_url).await {
        Ok(version) => Ok((version, None)),
        Err(error) => {
            let release = api.await.with_context(|| {
                format!("stable release redirect lookup failed ({error:#}); tried GitHub API")
            })?;
            Ok((parse_release_tag(&release.tag_name)?, Some(release)))
        }
    }
}

async fn stable_redirect_version(latest_url: &str) -> Result<Version> {
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .user_agent(format!("shine/{}", version::package()))
        .build()?
        .head(latest_url)
        .send()
        .await?;
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        bail!(
            "expected a release redirect, received HTTP {}",
            response.status()
        );
    }
    let location = header_to_str(response.headers(), "location")
        .context("missing release redirect location")?;
    parse_stable_redirect(location)
}

fn parse_stable_redirect(location: &str) -> Result<Version> {
    let version = location
        .strip_prefix(GITHUB_RELEASES)
        .and_then(|path| path.strip_prefix("/tag/v"))
        .or_else(|| location.strip_prefix("/biulight/shine/releases/tag/v"))
        .context("expected a Shine release tag URL")?;
    let version = Version::parse(version).context("invalid version in release redirect")?;
    if !version.pre.is_empty() {
        bail!("expected a stable release tag");
    }
    Ok(version)
}

pub(super) async fn download_asset_bytes(
    client: &reqwest::Client,
    download_url: &str,
    limit: u64,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>> {
    let mut response = client
        .get(download_url)
        .send()
        .await
        .with_context(|| format!("failed to download release asset from {download_url}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        bail!(
            "release asset request failed for {download_url}: HTTP {status}{}",
            format_error_body_suffix(&body)
        );
    }

    let total = response.content_length();
    if let Some(len) = total
        && len > limit
    {
        bail!(
            "release asset at {download_url} reports {len} bytes, exceeding the {limit}-byte limit"
        );
    }

    let mut bytes = Vec::new();
    progress(0, total);
    while let Some(chunk) = response
        .chunk()
        .await
        .context("failed to read release asset bytes")?
    {
        let received = bytes.len() as u64 + chunk.len() as u64;
        if received > limit {
            bail!(
                "release asset at {download_url} is {received} bytes, exceeding the {limit}-byte limit"
            );
        }
        bytes.extend_from_slice(&chunk);
        progress(received, total);
    }
    Ok(bytes)
}

pub(super) fn github_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .default_headers(default_headers()?)
        .timeout(Duration::from_secs(30))
        .build()
        .context("failed to build GitHub client")
}

fn github_auth_token() -> Option<String> {
    github_auth_token_from_vars(|name| std::env::var(name).ok())
}

fn github_auth_token_from_vars(mut var: impl FnMut(&str) -> Option<String>) -> Option<String> {
    for name in ["GITHUB_TOKEN", "GH_TOKEN"] {
        let Some(token) = var(name) else {
            continue;
        };
        let token = token.trim();
        if !token.is_empty() {
            return Some(token.to_string());
        }
    }
    None
}

fn auth_header_value(token: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(&format!("Bearer {token}")).context("invalid GitHub token header")
}

fn github_api_message(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct ErrorBody {
        message: String,
    }

    serde_json::from_str::<ErrorBody>(body)
        .ok()
        .map(|err| err.message)
        .filter(|message| !message.trim().is_empty())
}

fn header_to_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

impl GithubApiError {
    fn from_response(
        channel: ReleaseChannel,
        status: reqwest::StatusCode,
        headers: &HeaderMap,
        body: &str,
    ) -> Self {
        Self {
            channel,
            status,
            message: github_api_message(body).unwrap_or_else(|| {
                format_error_body_suffix(body)
                    .trim_start_matches(": ")
                    .to_string()
            }),
            rate_limit: GithubRateLimit::from_headers(headers),
        }
    }
}

impl GithubRateLimit {
    fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            remaining: header_to_str(headers, "x-ratelimit-remaining").map(str::to_string),
            reset: header_to_str(headers, "x-ratelimit-reset")
                .and_then(|value| value.parse::<u64>().ok()),
            resource: header_to_str(headers, "x-ratelimit-resource").map(str::to_string),
            retry_after: header_to_str(headers, "retry-after").map(str::to_string),
        }
    }
}

pub(crate) fn rate_limit_http_status(err: &anyhow::Error) -> Option<reqwest::StatusCode> {
    let err = err.downcast_ref::<GithubApiError>()?;
    (err.status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || (err.status == reqwest::StatusCode::FORBIDDEN
            && err.rate_limit.remaining.as_deref() == Some("0")))
    .then_some(err.status)
}

fn rate_limit_reset_from_error(err: &anyhow::Error, now_secs: u64) -> Option<u64> {
    let err = err.downcast_ref::<GithubApiError>()?;
    if !matches!(
        err.status,
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS
    ) {
        return None;
    }
    if err.rate_limit.remaining.as_deref() != Some("0") {
        return None;
    }
    let reset = err.rate_limit.reset?;
    (reset > now_secs).then_some(reset)
}

fn format_github_api_error(
    channel: ReleaseChannel,
    status: reqwest::StatusCode,
    api_message: &str,
    rate_limit: &GithubRateLimit,
) -> String {
    let mut formatted = format!(
        "GitHub {} release request failed: HTTP {status}",
        channel.as_str()
    );

    if !api_message.trim().is_empty() {
        formatted.push_str(&format!(": {api_message}"));
    }

    let mut rate_limit_parts = Vec::new();
    if let Some(remaining) = &rate_limit.remaining {
        rate_limit_parts.push(format!("remaining={remaining}"));
    }
    if let Some(reset) = rate_limit.reset {
        rate_limit_parts.push(format!("reset={reset}"));
    }
    if let Some(resource) = &rate_limit.resource {
        rate_limit_parts.push(format!("resource={resource}"));
    }
    if let Some(retry_after) = &rate_limit.retry_after {
        rate_limit_parts.push(format!("retry-after={retry_after}s"));
    }

    if !rate_limit_parts.is_empty() {
        formatted.push_str(&format!(" (rate limit: {})", rate_limit_parts.join(", ")));
    }

    formatted
}

fn format_error_body_suffix(body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        return String::new();
    }

    format!(": {}", truncate_for_error(body, 300))
}

fn truncate_for_error(value: &str, max_chars: usize) -> String {
    let mut truncated: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        truncated.push_str("...");
    }
    truncated
}

fn default_headers() -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        USER_AGENT,
        HeaderValue::from_str(&format!("shine/{}", version::package()))
            .context("invalid user-agent header")?,
    );
    if let Some(token) = github_auth_token() {
        headers.insert(AUTHORIZATION, auth_header_value(&token)?);
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_requires_the_official_repository_and_a_stable_tag() {
        for location in [
            "https://github.com/biulight/shine/releases/tag/v2.13.0",
            "/biulight/shine/releases/tag/v2.13.0",
        ] {
            assert_eq!(
                parse_stable_redirect(location).unwrap(),
                Version::new(2, 13, 0)
            );
        }
        for location in [
            "https://example.com/biulight/shine/releases/tag/v2.13.0",
            "http://github.com/biulight/shine/releases/tag/v2.13.0",
            "/biulight/other/releases/tag/v2.13.0",
            "/biulight/shine/releases/tag/preview",
            "/biulight/shine/releases/tag/v2.13.0-rc.1",
            "/biulight/shine/releases/tag/vv2.13.0",
            "/biulight/shine/releases/tag/v2.13.0/extra",
        ] {
            assert!(parse_stable_redirect(location).is_err(), "{location}");
        }
    }

    #[tokio::test]
    async fn stable_upgrade_uses_head_then_queries_api_only_if_needed() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        for (head_response, fallback) in [
            (
                "302 Found\r\nLocation: /biulight/shine/releases/tag/v1.2.3",
                false,
            ),
            ("302 Found\r\nLocation: /login", true),
            ("302 Found", true),
            ("200 OK", true),
            ("405 Method Not Allowed", true),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut socket).lines();
                assert_eq!(
                    lines.next_line().await.unwrap().as_deref(),
                    Some("HEAD /latest HTTP/1.1")
                );
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.is_empty() {
                        break;
                    }
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                let response = format!("HTTP/1.1 {head_response}\r\n\r\n");
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            let api = async {
                assert!(fallback, "unnecessary Releases API request");
                Ok(GithubRelease {
                    tag_name: "v2.0.0".into(),
                    body: String::new(),
                    assets: vec![],
                })
            };
            let result = resolve_stable_upgrade(&format!("{origin}/latest"), api)
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                result.0,
                if fallback {
                    Version::new(2, 0, 0)
                } else {
                    Version::new(1, 2, 3)
                }
            );
            assert_eq!(result.1.is_some(), fallback);
        }
    }

    #[test]
    fn github_auth_token_and_mode_follow_the_first_nonblank_token() {
        for (github, gh, expected) in [
            (
                Some(" github-value "),
                Some("gh-value"),
                Some("github-value"),
            ),
            (None, Some("gh-value"), Some("gh-value")),
            (None, Some(" token "), Some("token")),
            (Some("  "), Some("gh-value"), Some("gh-value")),
            (None, None, None),
        ] {
            let lookup = |name: &str| match name {
                "GITHUB_TOKEN" => github.map(str::to_owned),
                "GH_TOKEN" => gh.map(str::to_owned),
                _ => None,
            };
            assert_eq!(
                github_auth_token_from_vars(lookup).as_deref(),
                expected,
                "GITHUB_TOKEN={github:?}, GH_TOKEN={gh:?}"
            );
            let mode = if expected.is_some() {
                AuthMode::Token
            } else {
                AuthMode::Anonymous
            };
            assert_eq!(auth_mode_from_vars(lookup), mode);
        }
    }

    #[test]
    fn auth_header_value_formats_bearer_token() {
        assert_eq!(
            auth_header_value("secret-token").unwrap(),
            HeaderValue::from_static("Bearer secret-token")
        );
    }

    #[test]
    fn github_api_error_includes_json_message_and_rate_limit_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("1780937643"));
        headers.insert("x-ratelimit-resource", HeaderValue::from_static("core"));

        let err = GithubApiError::from_response(
            ReleaseChannel::Stable,
            reqwest::StatusCode::FORBIDDEN,
            &headers,
            r#"{"message":"API rate limit exceeded for 156.0.200.135."}"#,
        );
        let message = err.to_string();

        assert!(message.contains("GitHub stable release request failed: HTTP 403 Forbidden"));
        assert!(message.contains("API rate limit exceeded for 156.0.200.135."));
        assert!(message.contains("remaining=0"));
        assert!(message.contains("reset=1780937643"));
        assert!(message.contains("resource=core"));
    }

    #[test]
    fn rate_limit_status_and_reset_depend_on_http_status_and_remaining_quota() {
        use reqwest::StatusCode;
        let response = |status, remaining, body| {
            let mut headers = HeaderMap::new();
            headers.insert("x-ratelimit-remaining", HeaderValue::from_static(remaining));
            headers.insert("x-ratelimit-reset", HeaderValue::from_static("1780937643"));
            anyhow!(GithubApiError::from_response(
                ReleaseChannel::Stable,
                status,
                &headers,
                body
            ))
        };

        let limited = response(
            StatusCode::FORBIDDEN,
            "0",
            r#"{"message":"API rate limit exceeded"}"#,
        );
        assert_eq!(
            rate_limit_http_status(&limited),
            Some(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            rate_limit_reset_from_error(&limited, 1_780_000_000),
            Some(1_780_937_643)
        );

        for error in [
            response(StatusCode::FORBIDDEN, "12", r#"{"message":"forbidden"}"#),
            response(StatusCode::BAD_GATEWAY, "0", "gateway failure"),
        ] {
            assert_eq!(rate_limit_http_status(&error), None, "{error}");
            assert_eq!(
                rate_limit_reset_from_error(&error, 1_780_000_000),
                None,
                "{error}"
            );
        }
    }

    #[test]
    fn github_api_error_includes_truncated_non_json_body() {
        let body = "x".repeat(350);
        let err = GithubApiError::from_response(
            ReleaseChannel::Preview,
            reqwest::StatusCode::BAD_GATEWAY,
            &HeaderMap::new(),
            &body,
        );
        let message = err.to_string();

        assert!(message.contains("GitHub preview release request failed: HTTP 502 Bad Gateway"));
        assert!(message.contains(&"x".repeat(300)));
        assert!(message.ends_with("..."));
    }
}
