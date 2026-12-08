use super::*;
#[test]
fn picks_support_after_intro_and_keeps_complete_sentences() {
    let input = "Welcome to my blog.\n\nBackpropagation computes gradients using the chain rule. The optimizer updates model weights.\n\nSubscribe for updates.";
    let candidates = paragraphs(input);
    let query = terms("How does backpropagation update model weights?");
    let piece = best_piece(&candidates, &query, &[], 180).unwrap();
    assert!(piece.starts_with("Backpropagation"));
    assert!(piece.ends_with('.'));
    let sentence = best_piece(&candidates, &query, &[], 60).unwrap();
    assert!(sentence.ends_with('.'));
    assert!(!sentence.contains("Welcome"));
}
#[test]
fn code_blocks_unicode_and_unbreakable_text_are_not_cut() {
    assert_eq!(
        paragraphs("```rust\nlet x = 1;\n\nlet y = 2;\n```\n\nProse.").len(),
        2
    );
    assert!(
        best_piece(
            &["```rust\nvery long code\n```".into()],
            &terms("code"),
            &[],
            8
        )
        .is_none()
    );
    assert!(best_piece(&["猫".repeat(100)], &terms("猫"), &[], 30).is_none());
    let piece = best_piece(
        &["学習します。重みを更新します。".repeat(20)],
        &terms("学習します"),
        &[],
        90,
    )
    .unwrap();
    assert!(piece.len() <= 90 && piece.ends_with('。'));
    // A chunk that starts inside a split code block keeps the prose after the closing fence.
    assert_eq!(
        paragraphs("    run();\n}\n```\n\nProse after the code.\n\nMore prose."),
        ["run();\n}\n```", "Prose after the code.", "More prose."]
    );
    assert_eq!(
        paragraphs("Intro.\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\nOutro."),
        ["Intro.", "```rust\nfn a() {}\n\nfn b() {}\n```", "Outro."]
    );
}
#[test]
fn avoids_duplicate_and_contained_passages() {
    let first = "Attention computes pairwise token scores.".to_owned();
    let other = "Cross entropy measures next token prediction error.".to_owned();
    assert_eq!(
        best_piece(
            &[first.clone(), other.clone()],
            &terms("attention token prediction error"),
            &[first],
            300
        ),
        Some(other)
    );
}
#[test]
fn terms_lowercase_singularize_and_drop_stopwords() {
    let words = terms("The Models explain ΟΔΟΣ models, how MODELS learn");
    let expected: HashSet<String> = ["model", "learn", "οδος"].map(String::from).into();
    assert_eq!(words, expected);
}
