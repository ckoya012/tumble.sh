use super::*;
#[tokio::test]
async fn enrichment_is_nonblocking_durable_and_never_rewrites_answer_or_branch() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let gate = Arc::new(Semaphore::new(0));
    let router = axum::Router::new().route("/chat/completions", axum::routing::post({
            let gate = gate.clone();
            move |axum::Json(body): axum::Json<serde_json::Value>| {
                let gate = gate.clone();
                async move {
                    assert_eq!(body["stream"], false);
                    assert_eq!(body["reasoning"]["effort"], "low");
                    assert_eq!(body["max_tokens"], 512);
                    let input:serde_json::Value=serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
                    assert_eq!(input["additional_limit"],12);
                    assert_eq!(input["existing_concepts"].as_array().unwrap().len(),3);
                    if body["model"] == "satisfied" {
                        return axum::Json(serde_json::json!({"choices":[{"finish_reason":"stop","message":{"content":"[]"}}]}));
                    }
                    if body["model"] == "failure" {
                        return axum::Json(serde_json::json!({"choices":[{"finish_reason":"stop","message":{"content":"invalid annotation JSON"}}]}));
                    }
                    let permit = gate.acquire().await.unwrap();
                    permit.forget();
                    axum::Json(serde_json::json!({"choices":[{"finish_reason":"stop","message":{"content":"[\"Azure CNI Overlay\",\"pod CIDR\",\"NAT\",\"Hubble\",\"kube-proxy replacement\",\"Gateway API\",\"private endpoints\",\"invented term\",\"code mechanism\"]"}}]}))
                }
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (exploration, node) =
        crate::test_support::create_exploration(&pool, "AKS", &crate::access::token_hash("owner"))
            .await
            .unwrap();
    let id = crate::test_support::create_turn(&pool, exploration, node, "Compare networking", 30)
        .await
        .unwrap();
    let answer = format!("Cilium uses [[eBPF]], [[network policy]] and a [[CNI plugin]]. Azure CNI Overlay uses a separate pod CIDR and NAT. Hubble observes traffic; kube-proxy replacement handles services. Gateway API and private endpoints are integration concerns. {}\n\n`code mechanism`", "This explains how packets cross cluster boundaries and how policies control communication. ".repeat(40));
    crate::db::complete_turn(&pool, id, &answer).await.unwrap();
    let (child, _) = crate::db::create_child(&pool, exploration, node, "eBPF", Some(id), 20, 100)
        .await
        .unwrap();
    let slots = Arc::new(Semaphore::new(1));
    let job = ConceptAnnotationJob {
        pool: pool.clone(),
        llm: LlmClient::new(Some("test".into()), format!("http://{addr}"), "test".into()),
        slots: slots.clone(),
        prompt: "Compare networking".into(),
        excluded: vec!["AKS".into()],
    };
    let state = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        job.after_answer(id, &answer),
    )
    .await
    .unwrap();
    assert_eq!(state.concept_annotation_status, "pending");
    assert_eq!(
        state.concept_annotations,
        vec!["eBPF", "network policy", "CNI plugin"]
    );
    assert_eq!(slots.available_permits(), 0);
    assert_eq!(
        crate::db::turn(&pool, node, id).await.unwrap().response,
        answer
    );
    gate.add_permits(1);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let turn = crate::db::turn(&pool, node, id).await.unwrap();
            if turn.concept_annotation_status == "ready" {
                assert_eq!(
                    turn.concept_annotations.0,
                    vec![
                        "eBPF",
                        "network policy",
                        "CNI plugin",
                        "Azure CNI Overlay",
                        "pod CIDR",
                        "NAT",
                        "Hubble",
                        "kube-proxy replacement",
                        "Gateway API",
                        "private endpoints"
                    ]
                );
                assert_eq!(turn.response, answer);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let frozen: Option<String> =
        sqlx::query_scalar("SELECT origin_response FROM nodes WHERE id=$1")
            .bind(child.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(frozen.as_deref(), Some(answer.as_str()));
    assert_eq!(
        crate::db::node_turns(&pool, node).await.unwrap()[0]
            .concept_annotations
            .0
            .len(),
        10
    );
    let replacement =
        crate::test_support::revise_turn(&pool, exploration, node, id, "Compare networking")
            .await
            .unwrap();
    let archived = crate::db::history(&pool, node).await.unwrap();
    assert_eq!(
        archived[0].concept_annotations.0,
        vec![
            "eBPF",
            "network policy",
            "CNI plugin",
            "Azure CNI Overlay",
            "pod CIDR",
            "NAT",
            "Hubble",
            "kube-proxy replacement",
            "Gateway API",
            "private endpoints"
        ]
    );
    assert_eq!(archived[0].response, answer);
    let fresh = crate::db::turn(&pool, node, replacement).await.unwrap();
    assert!(fresh.concept_annotations.0.is_empty());
    assert_eq!(fresh.concept_annotation_status, "not_requested");
    crate::db::complete_turn(&pool, replacement, &answer)
        .await
        .unwrap();
    let failed_job = ConceptAnnotationJob {
        llm: LlmClient::new(
            Some("test".into()),
            format!("http://{addr}"),
            "failure".into(),
        ),
        ..job
    };
    assert_eq!(
        failed_job
            .after_answer(replacement, &answer)
            .await
            .concept_annotation_status,
        "pending"
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let turn = crate::db::turn(&pool, node, replacement).await.unwrap();
            if turn.concept_annotation_status == "failed" {
                assert_eq!(
                    turn.concept_annotations.0,
                    vec!["eBPF", "network policy", "CNI plugin"]
                );
                assert_eq!(turn.response, answer);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // A long answer may legitimately keep just its original three concepts.
    let satisfied =
        crate::test_support::create_turn(&pool, exploration, node, "Already enough concepts", 30)
            .await
            .unwrap();
    crate::db::complete_turn(&pool, satisfied, &answer)
        .await
        .unwrap();
    let satisfied_job = ConceptAnnotationJob {
        llm: LlmClient::new(
            Some("test".into()),
            format!("http://{addr}"),
            "satisfied".into(),
        ),
        ..failed_job
    };
    satisfied_job.after_answer(satisfied, &answer).await;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let turn = crate::db::turn(&pool, node, satisfied).await.unwrap();
            if turn.concept_annotation_status == "ready" {
                assert_eq!(
                    turn.concept_annotations.0,
                    vec!["eBPF", "network policy", "CNI plugin"]
                );
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test]
async fn capacity_and_expired_jobs_keep_existing_terms_and_terminate_pending_state() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let (exploration, node) =
        crate::test_support::create_exploration(&pool, "AKS", &crate::access::token_hash("owner"))
            .await
            .unwrap();
    let id = crate::test_support::create_turn(&pool, exploration, node, "Explain", 30)
        .await
        .unwrap();
    let answer = format!(
        "[[eBPF]] processes packets. {}",
        "A network policy selects workload traffic using stable identity labels. ".repeat(5)
    );
    crate::db::complete_turn(&pool, id, &answer).await.unwrap();
    let job = ConceptAnnotationJob {
        pool: pool.clone(),
        llm: LlmClient::new(
            Some("test".into()),
            "http://127.0.0.1:1".into(),
            "test".into(),
        ),
        slots: Arc::new(Semaphore::new(0)),
        prompt: "Explain".into(),
        excluded: vec![],
    };
    let state = job.after_answer(id, &answer).await;
    assert_eq!(state.concept_annotation_status, "ready");
    assert_eq!(state.concept_annotations, vec!["eBPF"]);
    sqlx::query("UPDATE turns SET concept_annotation_status='pending',concept_annotation_requested_at=now()-interval '31 seconds' WHERE id=$1").bind(id).execute(&pool).await.unwrap();
    crate::db::maintenance(&pool, 0).await.unwrap();
    let turn = crate::db::turn(&pool, node, id).await.unwrap();
    assert_eq!(turn.concept_annotation_status, "failed");
    assert_eq!(turn.concept_annotations.0, vec!["eBPF"]);
    assert_eq!(turn.response, answer);
}

#[test]
fn adaptive_selection_has_no_length_quota_and_only_a_safety_ceiling() {
    let candidates = (0..20)
        .map(|i| format!("mechanism {i}"))
        .collect::<Vec<_>>();
    let short = candidates.join(". ");
    assert_eq!(validate(&short, candidates.clone(), &[]).len(), 15);
    let long = format!("{short} {}", "Supporting explanation. ".repeat(200));
    assert_eq!(
        validate(&long, candidates.clone(), &[]),
        validate(&short, candidates, &[])
    );
    assert_eq!(
        validate(&long, vec!["mechanism 1", "mechanism 2"], &[]).len(),
        2
    );
    assert!(
        extract_marked_concepts(
            "**Bold wording** is emphasis, not a concept-selection instruction.",
            &[]
        )
        .is_empty()
    );
}

#[test]
fn validates_unique_exact_prose_concepts_without_semantic_blacklist() {
    let answer = "[[self-attention]] uses tokens. [[self-attention]] and **gradient descent** explain learning. [[training]] updates model weights. [[cross-entropy loss]] measures error. [[backpropagation]] computes gradients.";
    assert_eq!(
        extract_marked_concepts(answer, &[]),
        vec![
            "self-attention",
            "training",
            "cross-entropy loss",
            "backpropagation"
        ]
    );
    assert_eq!(
        validate(
            answer,
            vec!["invented phrase", "gradient descent", "training"],
            &[]
        ),
        vec!["gradient descent", "training"]
    );
    assert!(
        !extract_marked_concepts(answer, &["self-attention".into()])
            .contains(&"self-attention".into())
    );
}
#[test]
fn code_math_headings_links_and_quotes_cannot_create_annotations() {
    let answer = "## Heading mechanism\n\n`inline mechanism` and $math mechanism$\n\n```rust\ncode mechanism\n```\n\n[link mechanism](https://example.org)\n\n> quoted mechanism\n\nProse explains causal masking. 多頭注意機構を説明します。";
    let terms = [
        "Heading mechanism",
        "inline mechanism",
        "math mechanism",
        "code mechanism",
        "link mechanism",
        "quoted mechanism",
        "causal masking",
        "多頭注意機構",
    ]
    .into_iter()
    .map(str::to_owned);
    assert_eq!(
        validate(answer, terms, &[]),
        vec!["causal masking", "多頭注意機構"]
    );
}
#[test]
fn markers_in_protected_context_and_partial_words_are_rejected() {
    assert!(extract_marked_concepts("```text\n[[gradient descent]]\n```", &[]).is_empty());
    assert!(validate("antiattention", vec!["attention"], &[]).is_empty());
    assert!(extract_marked_concepts("[[unclosed", &[]).is_empty());
}
#[test]
fn short_and_slash_concepts_stay_linked_after_streaming_but_urls_do_not() {
    assert_eq!(
        extract_marked_concepts(
            "Use [[TCP/IP]] for [[I/O]] in [[Go]] and [[AI]], not [[https://example.org]].",
            &[]
        ),
        ["TCP/IP", "I/O", "Go", "AI"]
    );
}
