use anyhow::{Context as _, Result, bail, ensure};
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use url::{Host, Url};

fn web_url(value: &str) -> Result<Url> {
    ensure!(!value.chars().any(char::is_control), "Invalid URL");
    let url = Url::parse(value).context("Invalid URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "Expected an HTTP or HTTPS URL without credentials"
    );

    Ok(url)
}

fn loopback(url: &Url) -> Result<Option<NonZeroU16>> {
    match url.host() {
        Some(Host::Domain(name)) if name.trim_end_matches('.') == "localhost" => (),
        Some(Host::Ipv4(Ipv4Addr::LOCALHOST)) => (),
        Some(Host::Ipv4(ip)) if ip.is_loopback() || ip.is_unspecified() => {
            bail!("Use 127.0.0.1 for the host loopback address")
        }
        Some(Host::Ipv6(ip))
            if ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some() =>
        {
            bail!("Use 127.0.0.1 for the host loopback address")
        }
        _ => return Ok(None),
    }

    Ok(Some(
        url.port()
            .and_then(NonZeroU16::new)
            .context("Specify a non-default loopback port")?,
    ))
}

pub(super) fn browser_url(
    value: &str,
    remote: bool,
    mut forward: impl FnMut(NonZeroU16, bool) -> Result<u16>,
) -> Result<Url> {
    let mut url = web_url(value)?;
    if !remote {
        return Ok(url);
    }

    let port = loopback(&url)?;
    let mut redirects = url.query_pairs().filter(|(key, _)| key == "redirect_uri");
    let callback = if let Some((_, value)) = redirects.next() {
        ensure!(redirects.next().is_none(), "Ambiguous OAuth redirect");
        let target = Url::parse(&value).context("Invalid callback URL")?;
        if matches!(target.scheme(), "http" | "https") {
            loopback(&web_url(&value)?)?
        } else {
            None
        }
    } else {
        None
    };

    match (port, callback) {
        (Some(_), Some(_)) => bail!("Multiple loopback targets in one URL"),
        (Some(port), None) => {
            let local = forward(port, false)?;
            url.set_host(Some("127.0.0.1"))?;
            url.set_port(Some(local))
                .map_err(|()| anyhow::anyhow!("Invalid local port"))?;
        }
        (None, Some(port)) => {
            ensure!(
                forward(port, true)? == port.get(),
                "OAuth callback port unavailable"
            );
        }
        (None, None) => (),
    }

    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_and_oauth_requests_keep_the_query_and_redirect_uri() {
        let url = "https://login.example/start?redirect_uri=http%3A%2F%2Flocalhost%3A8123%2Fdone&state=xyz%2B#step";
        let mut calls = Vec::new();
        let browser = browser_url(url, true, |port, fixed| {
            calls.push((port.get(), fixed));
            Ok(8123)
        })
        .unwrap();

        assert_eq!(browser.as_str(), url);
        assert_eq!(calls, [(8123, true)]);
        browser_url(url, true, |_, _| Ok(9999)).unwrap_err();

        assert_eq!(
            browser_url("http://127.0.0.1:3000/test?a=1#b", true, |port, fixed| {
                assert!(!fixed);
                assert_eq!(port.get(), 3000);
                Ok(5555)
            })
            .unwrap()
            .as_str(),
            "http://127.0.0.1:5555/test?a=1#b"
        );

        browser_url(url, false, |_, _| unreachable!()).unwrap();
    }

    #[test]
    fn custom_callback_stays_in_the_external_url() {
        let url = "https://example.org/login?redirect_uri=exampleapp%3A%2F%2Freturn";
        assert_eq!(
            browser_url(url, true, |_, _| unreachable!())
                .unwrap()
                .as_str(),
            url
        );
    }

    #[test]
    fn invalid_and_ambiguous_targets_do_not_start_a_listener() {
        for value in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://name@example.com/",
            "http://localhost:0/",
            "http://localhost/",
            "http://127.0.0.2:8123/",
            "http://example.com/?redirect_uri=http://localhost:1&redirect_uri=http://localhost:2",
        ] {
            assert!(
                browser_url(value, true, |_, _| unreachable!()).is_err(),
                "{value}"
            );
        }
    }
}
