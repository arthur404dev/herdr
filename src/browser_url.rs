use std::net::{Ipv4Addr, Ipv6Addr};

const MAX_URL_BYTES: usize = 4096;

pub(crate) fn validate_browser_open_url(url: &str) -> Result<(), &'static str> {
    if url.is_empty() || url.len() > MAX_URL_BYTES {
        return Err("URL must be between 1 and 4096 bytes");
    }
    if url.chars().any(char::is_control)
        || url
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte == b'\\')
    {
        return Err("URL contains an invalid character");
    }
    if url.as_bytes().iter().enumerate().any(|(index, byte)| {
        *byte == b'%'
            && url
                .as_bytes()
                .get(index + 1..index + 3)
                .is_none_or(|hex| !hex.iter().all(u8::is_ascii_hexdigit))
    }) {
        return Err("URL contains an invalid percent escape");
    }

    let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err("URL must use https, or http for a loopback host");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err("URL must have a host and no userinfo");
    }

    let loopback = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, suffix) = bracketed
            .split_once(']')
            .ok_or("URL has a malformed IPv6 host")?;
        validate_port_suffix(suffix)?;
        let address = host
            .parse::<Ipv6Addr>()
            .map_err(|_| "URL has an invalid IPv6 host")?;
        address == Ipv6Addr::LOCALHOST
    } else {
        if authority.contains(['[', ']']) {
            return Err("URL has a malformed host");
        }
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        if host.contains(':') {
            return Err("IPv6 hosts must be bracketed");
        }
        if let Some(port) = port {
            validate_port(port)?;
        }
        validate_host(host)?;
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<Ipv4Addr>()
                .is_ok_and(|address| address.octets()[0] == 127)
    };

    if https || loopback {
        Ok(())
    } else {
        Err("http is allowed only for localhost or loopback IP addresses")
    }
}

fn validate_port_suffix(suffix: &str) -> Result<(), &'static str> {
    if suffix.is_empty() {
        Ok(())
    } else {
        validate_port(
            suffix
                .strip_prefix(':')
                .ok_or("URL has malformed text after its host")?,
        )
    }
}

fn validate_port(port: &str) -> Result<(), &'static str> {
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("URL port must be numeric");
    }
    if port.parse::<u16>().ok().filter(|port| *port != 0).is_none() {
        return Err("URL port must be between 1 and 65535");
    }
    Ok(())
}

fn validate_host(host: &str) -> Result<(), &'static str> {
    if host.is_empty() || host.len() > 253 {
        return Err("URL has an invalid host");
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return Ok(());
    }
    if !host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
    }) {
        return Err("URL has an invalid host");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_browser_open_url as validate;

    #[test]
    fn accepts_ratified_urls() {
        for url in [
            "https://example.com",
            "https://EXAMPLE.COM/path?token=private#fragment",
            "https://localhost:443",
            "https://127.0.0.1",
            "https://[2001:db8::1]:8443/path",
            "http://localhost",
            "http://LOCALHOST:3000/callback?code=secret#done",
            "http://127.0.0.0",
            "http://127.255.255.255:65535",
            "http://[::1]",
            "http://[0:0:0:0:0:0:0:1]:1",
            "https://example.com/%2F?q=%ab",
        ] {
            assert_eq!(validate(url), Ok(()), "expected acceptance: {url}");
        }

        let exactly_limit = format!("https://example.com/{}", "a".repeat(4096 - 20));
        assert_eq!(exactly_limit.len(), 4096);
        assert_eq!(validate(&exactly_limit), Ok(()));
    }

    #[test]
    fn rejects_urls_outside_policy() {
        for url in [
            "",
            "HTTPS://example.com",
            "ftp://example.com",
            "example.com",
            "https://",
            "https:///path",
            "https://user@example.com",
            "https://user:pass@example.com",
            "https://example.com\\@evil.test",
            "https://example.com evil.test",
            "https://example.com\n/path",
            "https://example.com\u{7f}",
            "https://exa_mple.com",
            "https://-example.com",
            "https://example-.com",
            "https://example..com",
            "https://.example.com",
            "https://example.com.",
            "https://[::1",
            "https://::1",
            "https://[::1]evil.test",
            "https://[::1]:",
            "https://[::1]:abc",
            "https://[::1]:0",
            "https://[::1]:65536",
            "https://example.com:",
            "https://example.com:abc",
            "https://example.com:0",
            "https://example.com:65536",
            "https://example.com:80:90",
            "https://example.com/%",
            "https://example.com/%2",
            "https://example.com/%xz",
            "http://example.com",
            "http://localhost.evil.test",
            "http://evil-localhost",
            "http://127.0.0.0.evil.test",
            "http://126.255.255.255",
            "http://128.0.0.0",
            "http://[::2]",
            "http://[2001:db8::1]",
        ] {
            assert!(validate(url).is_err(), "expected rejection: {url}");
        }

        let over_limit = format!("https://example.com/{}", "a".repeat(4096 - 19));
        assert_eq!(over_limit.len(), 4097);
        assert!(validate(&over_limit).is_err());
    }
}
