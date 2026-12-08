use crate::Error;
use reqwest::{Client, Url};
use scraper::{Html, Selector};
use std::net::IpAddr;
use std::time::Duration;

pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && !ip.is_multicast()
                && a != 0
                && a < 240
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0 && c == 0)
                && !(a == 192 && b == 88 && c == 99)
                && !(a == 198 && (b == 18 || b == 19))
        }
        IpAddr::V6(ip) => {
            // Only global unicast; exclude mapped IPv4, documentation and protocol assignments.
            let s = ip.segments();
            s[0] & 0xe000 == 0x2000
                && !(s[0] == 0x2001 && (s[1] <= 0x1ff || s[1] == 0xdb8))
                && !(s[0] == 0x2002)
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}

fn validate_url(url: &Url) -> Result<(), Error> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port_or_known_default(), Some(80 | 443))
    {
        return Err(
            "article URL must use public HTTP(S) on port 80/443 without credentials".into(),
        );
    }
    Ok(())
}

pub fn clean_html(html: &str) -> String {
    let document = Html::parse_document(html);
    let article = Selector::parse("article").unwrap();
    let main = Selector::parse("main").unwrap();
    let root = document
        .select(&article)
        .next()
        .or_else(|| document.select(&main).next())
        .unwrap_or_else(|| document.root_element());
    let mut text = String::new();
    for node in root.descendants() {
        if let Some(value) = node.value().as_text() {
            let excluded = node.ancestors().any(|ancestor| {
                ancestor.value().as_element().is_some_and(|e| {
                    matches!(
                        e.name(),
                        "script"
                            | "style"
                            | "nav"
                            | "footer"
                            | "header"
                            | "noscript"
                            | "svg"
                            | "head"
                            | "aside"
                            | "form"
                    )
                })
            });
            if !excluded {
                text.push_str(value);
                text.push(' ');
            }
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Converts the HTML of an HN comment or post into Markdown-like text that keeps its structure:
/// `<p>` becomes a blank line, `<pre>` becomes a fenced code block with its lines intact, and
/// inline tags (`<i>`, `<a>`) add no spaces. The chunker splits on these paragraph boundaries.
pub fn hn_text(html: &str) -> String {
    use ego_tree::iter::Edge;
    use scraper::Node;
    let fragment = Html::parse_fragment(html);
    let mut text = String::new();
    let mut in_pre = false;
    for edge in fragment.root_element().traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Text(value) if in_pre => text.push_str(value),
                Node::Text(value) => {
                    // Collapse whitespace but keep one space where the source had any.
                    if value.starts_with(char::is_whitespace) {
                        text.push(' ');
                    }
                    text.push_str(&value.split_whitespace().collect::<Vec<_>>().join(" "));
                    if value.ends_with(char::is_whitespace) && !value.trim().is_empty() {
                        text.push(' ');
                    }
                }
                Node::Element(element) if element.name() == "p" => text.push_str("\n\n"),
                Node::Element(element) if element.name() == "pre" => {
                    in_pre = true;
                    text.push_str("\n\n```\n");
                }
                _ => {}
            },
            Edge::Close(node) => {
                if node.value().as_element().is_some_and(|e| e.name() == "pre") {
                    in_pre = false;
                    text.truncate(text.trim_end_matches('\n').len());
                    text.push_str("\n```\n\n");
                }
            }
        }
    }
    // Trim each prose line and keep at most one blank line between blocks; code lines stay as is.
    let mut result = String::new();
    let mut in_fence = false;
    let mut blank = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_fence = !in_fence;
        }
        let line = if in_fence {
            line.trim_end()
        } else {
            line.trim()
        };
        if line.is_empty() && !in_fence {
            blank = !result.is_empty();
            continue;
        }
        if blank {
            result.push_str("\n\n");
        } else if !result.is_empty() {
            result.push('\n');
        }
        blank = false;
        result.push_str(line);
    }
    result
}

fn blocked_page(html: &str) -> bool {
    let document = Html::parse_document(html);
    let selector = Selector::parse("title").unwrap();
    let title = document
        .select(&selector)
        .next()
        .map(|element| element.text().collect::<String>().trim().to_lowercase())
        .unwrap_or_default();
    matches!(
        title.as_str(),
        "just a moment..."
            | "access denied"
            | "attention required! | cloudflare"
            | "verify you are human"
            | "checking your browser"
            | "sign in"
            | "log in"
    )
}

/// Changing extraction semantics invalidates successful cached articles on replay.
pub const EXTRACTOR_VERSION: &str = "readability_markdown_v4";
const MAX_DOM_ELEMENTS: usize = 100_000;

#[derive(Default)]
pub struct Extracted {
    pub text: String,
    pub title: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<String>,
}

fn metadata(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().chars().take(2000).collect::<String>())
        .filter(|s| !s.is_empty())
}

fn check_readable_text(text: &str) -> Result<(), Error> {
    if text.chars().filter(|c| !c.is_whitespace()).count() < 100 {
        return Err("insufficient_content: article yielded fewer than 100 non-whitespace characters of readable text; may be interactive, JavaScript-only, or empty".into());
    }
    Ok(())
}

/// Pure extraction: no scripts, subresources, or outgoing links are fetched.
pub fn extract_html(html: &str, source: &str) -> Result<Extracted, Error> {
    if blocked_page(html) {
        return Err("blocked_page: article returned a login or bot-challenge page".into());
    }
    let config = dom_smoothie::Config {
        text_mode: dom_smoothie::TextMode::Markdown,
        char_threshold: 100,
        max_elements_to_parse: MAX_DOM_ELEMENTS,
        ..Default::default()
    };
    let article = dom_smoothie::Readability::new(html, Some(source), Some(config))?
        .parse()
        .map_err(|e| format!("extraction_failed: {e}; static HTML has no usable main content"))?;
    // Inspect extracted HTML rather than Markdown: link URLs/formatting must not
    // make an empty or link-directory page pass our readable-content floor.
    let content = Html::parse_fragment(&article.content);
    let visible = content.root_element().text().collect::<Vec<_>>().join(" ");
    check_readable_text(&visible)?;
    let normalized = visible
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if normalized.chars().count() < 1200
        && ((normalized.contains("we use cookies")
            && (normalized.contains("accept all") || normalized.contains("manage preferences")))
            || (normalized.contains("enable javascript")
                && (normalized.contains("verify you are human")
                    || normalized.contains("checking your browser")))
            || (normalized.contains("sign in to continue") && normalized.contains("password")))
    {
        return Err(
            "blocked_page: extracted content is a consent, login, or browser-challenge wall".into(),
        );
    }
    let links = Selector::parse("a").unwrap();
    let linked_chars: usize = content
        .select(&links)
        .map(|a| {
            a.text()
                .flat_map(str::chars)
                .filter(|c| !c.is_whitespace())
                .count()
        })
        .sum();
    let total_chars = visible.chars().filter(|c| !c.is_whitespace()).count();
    if linked_chars as f64 / total_chars as f64 > 0.65 {
        return Err(
            "low_quality_content: extracted text is predominantly links, not article prose".into(),
        );
    }
    let mut text = article.text_content.trim().to_owned();
    if text.lines().any(|line| {
        matches!(
            line.trim().to_lowercase().as_str(),
            "loading…" | "loading..." | "loading"
        )
    }) {
        text.push_str("\n\n[Extraction warning: this static page contains an unloaded dynamic section. Its interactive results and tables may be missing; do not infer their values from this excerpt.]");
    }
    if text.is_empty() {
        return Err("insufficient_content: empty formatted article".into());
    }
    Ok(Extracted {
        text,
        title: metadata(Some(article.title)),
        author: metadata(article.byline),
        published_at: metadata(article.published_time),
    })
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Article {
    #[serde(default)]
    pub extractor_version: String,
    pub text: String,
    #[serde(default)]
    pub article_title: Option<String>,
    #[serde(default)]
    pub article_author: Option<String>,
    #[serde(default)]
    pub article_published_at: Option<String>,
    #[serde(default)]
    pub extraction_method: String,
    pub resolved_url: String,
    pub encoding: String,
    pub encoding_fallback: bool,
    pub fetched_at: u64,
}

pub fn decode(bytes: &[u8], content_type: &str) -> Result<(String, String, bool), Error> {
    use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
    let header = content_type.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches(['\"', '\'']).to_owned())
    });
    let preview = String::from_utf8_lossy(&bytes[..bytes.len().min(8192)]);
    let document = Html::parse_document(&preview);
    let meta = Selector::parse("meta").unwrap();
    let declared = header.or_else(|| {
        document.select(&meta).find_map(|element| {
            if let Some(charset) = element.value().attr("charset") {
                return Some(charset.to_owned());
            }
            let content = element.value().attr("content")?;
            content.split(';').find_map(|part| {
                let (key, value) = part.trim().split_once('=')?;
                key.eq_ignore_ascii_case("charset")
                    .then(|| value.trim().to_owned())
            })
        })
    });
    let bom = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    let fallback = bom.is_none() && declared.is_none() && std::str::from_utf8(bytes).is_err();
    let encoding = if let Some(bom) = bom {
        bom
    } else if let Some(label) = declared {
        Encoding::for_label(label.as_bytes()).ok_or("unsupported declared article charset")?
    } else if fallback {
        WINDOWS_1252
    } else {
        UTF_8
    };
    let (text, _, errors) = encoding.decode(bytes);
    if errors {
        return Err("article contains invalid bytes for its encoding".into());
    }
    Ok((text.into_owned(), encoding.name().to_owned(), fallback))
}

fn check_size(size: u64, max_bytes: u64) -> Result<(), Error> {
    if max_bytes != 0 && size > max_bytes {
        return Err(format!("article exceeds configured limit of {max_bytes} decompressed bytes; increase --max-article-bytes or use 0 for no size cap (nothing was truncated)").into());
    }
    Ok(())
}

fn append_body(bytes: &mut Vec<u8>, chunk: &[u8], max_bytes: u64) -> Result<(), Error> {
    let size = bytes
        .len()
        .checked_add(chunk.len())
        .ok_or("article size overflow")?;
    check_size(u64::try_from(size)?, max_bytes)?;
    bytes.try_reserve(chunk.len())?;
    bytes.extend_from_slice(chunk);
    Ok(())
}

#[derive(Clone)]
pub struct Crawler {
    last: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, tokio::time::Instant>>>,
    delay: Duration,
    retry_after: Option<Duration>,
}
impl Crawler {
    pub fn new(delay: Duration) -> Self {
        Self {
            last: Default::default(),
            delay,
            retry_after: None,
        }
    }
    async fn pace(&mut self, host: &str) {
        loop {
            let wait = {
                let mut last = self.last.lock().expect("crawler pacing mutex poisoned");
                let now = tokio::time::Instant::now();
                last.retain(|_, time| *time + self.delay > now);
                if let Some(time) = last.get(host) {
                    Some(*time + self.delay)
                } else {
                    last.insert(host.to_owned(), now);
                    None
                }
            };
            match wait {
                Some(time) => tokio::time::sleep_until(time).await,
                None => return,
            }
        }
    }
    pub async fn fetch(
        &mut self,
        source: &str,
        retries: u32,
        max_bytes: u64,
    ) -> Result<Article, Error> {
        for attempt in 0..=retries {
            self.retry_after = None;
            let result = self.fetch_once(source, max_bytes).await;
            let retry = result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<reqwest::Error>())
                .is_some_and(|e| {
                    e.is_connect()
                        || e.is_timeout()
                        || e.is_body()
                        || e.status().is_some_and(|s| {
                            s.as_u16() == 429 || s.as_u16() == 408 || s.is_server_error()
                        })
                });
            if !retry || attempt == retries {
                return result;
            }
            tokio::time::sleep(
                self.retry_after
                    .take()
                    .unwrap_or_else(|| Duration::from_secs(2_u64.pow(attempt.min(5)))),
            )
            .await;
        }
        unreachable!()
    }
    async fn fetch_once(&mut self, source: &str, max_bytes: u64) -> Result<Article, Error> {
        let mut url = Url::parse(source)?;
        for hop in 0..=5 {
            validate_url(&url)?;
            let host = url.host_str().unwrap().trim_matches(['[', ']']);
            let port = url.port_or_known_default().unwrap();
            let addresses: Vec<_> = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::net::lookup_host((host, port)),
            )
            .await??
            .collect();
            if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
                return Err("article host resolves to a nonpublic or invalid address".into());
            }
            let client = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("Tumble-KnowledgeBot/1.0 (article retrieval for AI answers)")
                .timeout(Duration::from_secs(20))
                .resolve_to_addrs(host, &addresses)
                .build()?;
            self.pace(host).await;
            let mut response = crate::http::send(client.get(url.clone()), 0).await?;
            if response.status().is_redirection() {
                if hop == 5 {
                    return Err("too many article redirects".into());
                }
                let location = response
                    .headers()
                    .get("location")
                    .ok_or("redirect has no location")?
                    .to_str()?;
                url = url.join(location)?;
                continue;
            }
            self.retry_after = crate::http::retry_after(&response);
            response = response.error_for_status()?;
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("");
            let content_type = content_type.to_owned();
            let html = content_type.starts_with("text/html")
                || content_type.starts_with("application/xhtml+xml");
            if !html && !content_type.starts_with("text/plain") {
                return Err("unsupported article content type (HTML/text only)".into());
            }
            if let Some(length) = response.content_length() {
                check_size(length, max_bytes)?;
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                append_body(&mut bytes, &chunk, max_bytes)?;
            }
            let (decoded, encoding, encoding_fallback) = decode(&bytes, &content_type)?;
            let extracted = if html {
                extract_html(&decoded, url.as_str())?
            } else {
                check_readable_text(&decoded)?;
                Extracted {
                    text: decoded.trim().to_owned(),
                    ..Default::default()
                }
            };
            return Ok(Article {
                extractor_version: EXTRACTOR_VERSION.into(),
                text: extracted.text,
                article_title: extracted.title,
                article_author: extracted.author,
                article_published_at: extracted.published_at,
                extraction_method: if html {
                    "readability_markdown"
                } else {
                    "plain_text"
                }
                .into(),
                resolved_url: url.to_string(),
                encoding,
                encoding_fallback,
                fetched_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs(),
            });
        }
        unreachable!()
    }
}

#[cfg(test)]
#[path = "tests/article.rs"]
mod tests;
