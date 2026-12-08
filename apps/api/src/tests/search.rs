//! Checks that search excerpts are bounded Unicode text with separate match flags.
//! Text that looks like HTML must stay literal text rather than becoming markup.

use super::*;
#[test]
fn excerpt_is_bounded_unicode_text_not_html() {
    let value = format!("<script>literal</script> {}\u{1}GPU\u{2}", "界".repeat(10));
    let parts = excerpt(&value);
    assert!(
        parts
            .iter()
            .any(|s| s.text.contains("<script>literal</script>"))
    );
    assert!(parts.iter().any(|s| s.matched && s.text == "GPU"));
    assert!(
        excerpt(&"界".repeat(1000))
            .iter()
            .map(|s| s.text.chars().count())
            .sum::<usize>()
            <= 361
    );
}
