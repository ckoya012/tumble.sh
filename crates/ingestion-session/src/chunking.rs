//! Token-sized chunks for embedding. Sizes are counted with `cl100k_base`, the tokenizer of
//! OpenAI `text-embedding-3-*`, and boundaries follow Markdown structure: headings, then
//! paragraphs and code blocks, then sentences, then words. A chunk never cuts a word or a
//! Unicode character, and each chunk is one document's text only.
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;
use text_splitter::{ChunkConfig, MarkdownSplitter, TextSplitter};
use tiktoken_rs::CoreBPE;

/// Largest chunk in embedding tokens.
pub const CHUNK_TOKENS: usize = 1024;
/// Tokens a chunk repeats from the end of the previous one (12.5%), so a passage that falls on
/// a boundary is still whole in one chunk.
pub const CHUNK_OVERLAP_TOKENS: usize = 128;

fn chunk_config() -> ChunkConfig<CoreBPE> {
    let tokenizer = tiktoken_rs::cl100k_base().expect("bundled cl100k_base tokenizer loads");
    ChunkConfig::new(CHUNK_TOKENS)
        .with_sizer(tokenizer)
        .with_overlap(CHUNK_OVERLAP_TOKENS)
        .expect("overlap is smaller than the chunk size")
}

static MARKDOWN_SPLITTER: LazyLock<MarkdownSplitter<CoreBPE>> =
    LazyLock::new(|| MarkdownSplitter::new(chunk_config()));
static PLAIN_TEXT_SPLITTER: LazyLock<TextSplitter<CoreBPE>> =
    LazyLock::new(|| TextSplitter::new(chunk_config()));

/// Splits one document's Markdown or plain text into overlapping chunks of at most
/// [`CHUNK_TOKENS`] tokens. Empty or whitespace-only text gives no chunks.
///
/// If the Markdown parser panics on the text, the text is split as plain text (same sizes,
/// split on paragraphs, sentences and words) and `source` is logged, so one document the parser
/// cannot handle never ends a run. Catching the panic needs `panic = "unwind"`, the default.
pub fn markdown_chunks<'a>(text: &'a str, source: &str) -> Vec<&'a str> {
    catch_unwind(AssertUnwindSafe(|| {
        MARKDOWN_SPLITTER.chunks(text).collect()
    }))
    .unwrap_or_else(|_| {
        eprintln!("Markdown parser panicked on {source}; split as plain text");
        PLAIN_TEXT_SPLITTER.chunks(text).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_count(text: &str) -> usize {
        tiktoken_rs::cl100k_base()
            .unwrap()
            .encode_ordinary(text)
            .len()
    }

    #[test]
    fn short_text_is_one_chunk_and_blank_text_is_none() {
        assert_eq!(
            markdown_chunks("A short comment.", "test"),
            ["A short comment."]
        );
        assert!(markdown_chunks("  \n\n ", "test").is_empty());
    }

    #[test]
    fn text_the_markdown_parser_panics_on_is_split_as_plain_text() {
        // pulldown-cmark 0.13.6 panics on this block-quoted heading with an attribute block.
        let text = ">  Title\n>  {body}\n>  ----\n";
        assert_eq!(markdown_chunks(text, "test"), [text.trim()]);
    }

    #[test]
    fn long_markdown_is_split_on_paragraphs_within_the_token_limit_with_overlap() {
        let paragraphs: Vec<String> = (0..120)
            .map(|n| {
                format!("Paragraph {n} explains write-ahead logging and checkpoints in detail.")
            })
            .collect();
        let text = format!("# Storage\n\n{}", paragraphs.join("\n\n"));
        let chunks = markdown_chunks(&text, "test");
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(token_count(chunk) <= CHUNK_TOKENS);
            // Paragraph boundaries are kept: no chunk starts or ends inside a sentence.
            assert!(chunk.ends_with('.'), "{chunk:?}");
        }
        // The start of every later chunk repeats text from the end of the previous chunk.
        for pair in chunks.windows(2) {
            let first_line = pair[1].lines().next().unwrap();
            assert!(
                pair[0].contains(first_line),
                "no overlap before {first_line:?}"
            );
        }
    }
}
