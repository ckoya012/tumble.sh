use super::*;
#[tokio::test]
async fn per_host_pacing_bounds_repeated_requests() {
    let delay = Duration::from_millis(20);
    let mut crawler = Crawler::new(delay);
    crawler.pace("publisher.example").await;
    let first = *crawler
        .last
        .lock()
        .unwrap()
        .get("publisher.example")
        .unwrap();
    crawler.pace("other.example").await;
    crawler.pace("publisher.example").await;
    assert!(first.elapsed() >= delay);
    assert!(crawler.last.lock().unwrap().len() <= 2);
}

#[test]
fn marks_partial_dynamic_sections_without_inventing_results() {
    let html = format!(
        "<html><title>Security fix delays</title><body><article><h1>Security fix delays</h1><p>Loading…</p><p>{}</p></article></body></html>",
        "The methodology compares distribution security advisories and package publication times. "
            .repeat(12)
    );
    let result = extract_html(&html, "https://example.org/").unwrap();
    assert!(result.text.contains("Extraction warning:"));
    assert!(result.text.contains("do not infer their values"));
}

#[test]
fn readability_selects_real_article_and_preserves_structure_metadata() {
    let html = include_str!("../../../../tests/python/fixtures/structured_article.html");
    let article = extract_html(html, "https://example.org/article").unwrap();
    assert_eq!(
        article.title.as_deref(),
        Some("Building reliable interfaces")
    );
    assert_eq!(article.author.as_deref(), Some("Ada Example"));
    assert_eq!(
        article.published_at.as_deref(),
        Some("2026-01-02T12:00:00Z")
    );
    for expected in [
        "Useful heading",
        "First practical paragraph",
        "Second practical paragraph",
        "First list item",
        "Second list item",
        "fn main()",
        "    println!",
        "Column A",
        "Cell B",
        "Final sentence",
    ] {
        assert!(
            article.text.contains(expected),
            "missing {expected}: {}",
            article.text
        );
    }
    assert!(article.text.contains("\n\n"), "paragraph structure lost");
    assert!(article.text.contains("#"), "heading formatting lost");
    assert!(article.text.contains("```"), "code formatting lost");
    assert!(!article.text.contains("UNRELATED TEASER"));
    assert!(!article.text.contains("NAVIGATION NOISE"));
    assert!(!article.text.contains("HIDDEN PROMOTION"));
    assert!(!article.text.contains("alert("));
}

#[test]
fn readability_handles_nonsemantic_article_containers_and_unicode() {
    let html = format!("<html><head><title>猫 and Rust</title></head><body><nav>{}</nav><div class='post-content'><h1>猫 and Rust</h1><p>{}</p><p>最後の段落です。</p></div></body></html>",
            "<a href='/'>MENU</a>".repeat(30),
            "猫とRustの文章。This meaningful paragraph explains how reliable data extraction works, with careful checks and complete evidence. ".repeat(5));
    let article = extract_html(&html, "https://example.org/").unwrap();
    assert!(article.text.contains("最後の段落です。"));
    assert!(article.text.contains("猫とRust"));
    assert!(!article.text.contains("MENU"));
}

#[test]
fn rejects_short_script_shells_and_boilerplate() {
    for html in [
            "<title>An app</title><div id='root'>Loading...</div><script>document.body.innerHTML='An article loaded remotely';</script>".to_owned(),
            format!("<title>Privacy choices</title><main><p>We use cookies. Accept all cookies or manage preferences. {}</p></main>", "Select your preferences and consent to continue. ".repeat(8)),
            format!("<title>Just a moment...</title><main>{}</main>", "Checking the security of your connection. ".repeat(20)),
        ] {
            assert!(extract_html(&html, "https://example.org/").is_err());
        }
    assert!(check_readable_text(&" ".repeat(500)).is_err());
    assert!(check_readable_text(&"a".repeat(99)).is_err());
    assert!(check_readable_text(&"猫".repeat(100)).is_ok());
}

#[test]
fn rejects_link_directories_and_excessive_dom() {
    let html = format!(
        "<main><p>{}</p></main>",
        "<a href='/destination'>An unrelated directory link to another page.</a> ".repeat(40)
    );
    assert!(extract_html(&html, "https://example.org/").is_err());
    let html = format!(
        "<body>{}</body>",
        "<span>x</span>".repeat(MAX_DOM_ELEMENTS + 1)
    );
    let error = extract_html(&html, "https://example.org/")
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("too many elements"), "{error}");
}

#[test]
fn old_cache_json_remains_readable_but_is_not_current() {
    let cached: Article = serde_json::from_value(serde_json::json!({
        "extractor_version":"html_dom_v2", "text":"old body", "resolved_url":"https://example.org/",
        "encoding":"UTF-8", "encoding_fallback":false, "fetched_at":1
    }))
    .unwrap();
    assert_ne!(cached.extractor_version, EXTRACTOR_VERSION);
    assert!(cached.article_title.is_none());
}

#[test]
fn large_bodies_are_complete_or_rejected_never_truncated() {
    let max_bytes = 4 * 1024 * 1024;
    let body = vec![b'x'; 2_000_001];
    let mut downloaded = Vec::new();
    for chunk in body.chunks(65_536) {
        append_body(&mut downloaded, chunk, max_bytes).unwrap();
    }
    assert_eq!(downloaded, body);
    assert!(check_size(max_bytes + 1, max_bytes).is_err());
    assert!(check_size(u64::MAX, 0).is_ok());
    let mut limited = b"abc".to_vec();
    assert!(append_body(&mut limited, b"de", 4).is_err());
    assert_eq!(limited, b"abc");
    append_body(&mut limited, b"de", 5).unwrap();
    append_body(&mut limited, b"fg", 0).unwrap();
    assert_eq!(limited, b"abcdefg");
}

#[test]
fn rejects_internal_addresses() {
    for address in [
        "127.0.0.1",
        "10.1.2.3",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "2001:db8::1",
        "192.0.2.1",
    ] {
        assert!(!public_ip(address.parse().unwrap()), "{address}");
    }
    assert!(public_ip("8.8.8.8".parse().unwrap()));
    assert!(validate_url(&Url::parse("file:///etc/passwd").unwrap()).is_err());
    assert!(validate_url(&Url::parse("http://example.com:8080").unwrap()).is_err());
}
#[tokio::test]
async fn never_fetches_loopback() {
    let error = Crawler::new(Duration::from_millis(500))
        .fetch("http://127.0.0.1/private", 0, 4 * 1024 * 1024)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("nonpublic"));
}
#[test]
fn extracts_article_not_scripts_or_navigation() {
    assert_eq!(
        clean_html(
            "<nav>menu</nav><article><h1>Title</h1><p>A &amp; B</p><script>bad()</script><style>bad</style></article><footer>footer</footer>"
        ),
        "Title A & B"
    );
}
#[test]
fn hn_text_keeps_paragraphs_and_code_without_splitting_words() {
    assert_eq!(
        hn_text(
            "First &amp; un<i>believ</i>able.<p>See <a href=\"https://x.example\">the docs</a> now.<p><pre><code>fn main() {\n    run();\n}\n</code></pre><p>Done. <i>a</i> <i>b</i>"
        ),
        "First & unbelievable.\n\nSee the docs now.\n\n```\nfn main() {\n    run();\n}\n```\n\nDone. a b"
    );
}
#[test]
fn decodes_legacy_and_declared_charsets() {
    let (text, name, fallback) = decode(b"caf\xe9", "text/html").unwrap();
    assert_eq!(text, "café");
    assert_eq!(name, "windows-1252");
    assert!(fallback);
    assert_eq!(
        decode(b"caf\xe9", "text/html; charset=iso-8859-1")
            .unwrap()
            .0,
        "café"
    );
    assert!(decode(b"caf\xe9", "text/html; charset=utf-8").is_err());
    assert_eq!(decode("猫".as_bytes(), "text/html").unwrap().0, "猫");
}
#[test]
fn rejects_known_challenge_pages() {
    assert!(blocked_page(
        "<title>Just a moment...</title><p>Please enable JavaScript</p>"
    ));
    assert!(!blocked_page(
        "<title>How to handle access denied errors</title>"
    ));
}
#[tokio::test]
async fn cloned_crawlers_share_host_reservations() {
    let delay = Duration::from_millis(20);
    let mut first = Crawler::new(delay);
    let mut second = first.clone();
    first.pace("publisher.example").await;
    let started = tokio::time::Instant::now();
    second.pace("publisher.example").await;
    assert!(started.elapsed() >= delay);
    second.pace("other.example").await;
    assert!(second.last.lock().unwrap().contains_key("other.example"));
}
