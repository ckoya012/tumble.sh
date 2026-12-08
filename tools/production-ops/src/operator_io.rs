//! Re-exports shared operator utilities plus production-ops specific functions.
use reqwest::Url;
pub use tumble_operator_io::*;

/// Monitoring destinations permit HTTPS or loopback HTTP, never embedded credentials.
pub fn monitor_destination(value: &str) -> OpsResult<Url> {
    let url = Url::parse(value).map_err(|_| "unsafe_monitor_destination")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
        || !(url.scheme() == "https"
            || url.scheme() == "http"
                && matches!(
                    url.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
                ))
    {
        return Err("unsafe_monitor_destination".into());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitoring_refuses_credential_leaks_and_remote_plaintext() {
        for url in [
            "http://example.com/status",
            "https://user:secret@example.com",
            "https://example.com/#secret",
        ] {
            assert!(monitor_destination(url).is_err());
        }
        assert!(monitor_destination("http://127.0.0.1:3001/api/monitoring").is_ok());
    }
}
