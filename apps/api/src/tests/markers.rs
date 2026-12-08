//! Checks concept markers split across stream chunks, including Unicode text.
//! Malformed markers must remain readable text, and ordinary brackets must not delay output.

use super::*;

#[test]
fn parses_markers_split_across_chunks() {
    let mut parser = MarkerParser::default();
    assert_eq!(parser.push("Try ["), vec![Segment::Text("Try ".into())]);
    assert!(parser.push("[self-att").is_empty());
    assert_eq!(
        parser.push("ention]] now"),
        vec![
            Segment::Concept("self-attention".into()),
            Segment::Text(" now".into())
        ]
    );
}

#[test]
fn parses_multiple_concepts_and_unicode() {
    let mut parser = MarkerParser::default();
    assert_eq!(
        parser.push("[[tokens]] meet [[embeddings]] — café"),
        vec![
            Segment::Concept("tokens".into()),
            Segment::Text(" meet ".into()),
            Segment::Concept("embeddings".into()),
            Segment::Text(" — café".into())
        ]
    );
}

#[test]
fn unmatched_and_empty_markers_become_text() {
    let mut unmatched = MarkerParser::default();
    assert_eq!(
        unmatched.push("before [[unfinished"),
        vec![Segment::Text("before ".into())]
    );
    assert_eq!(
        unmatched.finish(),
        vec![Segment::Text("[[unfinished".into())]
    );

    let mut empty = MarkerParser::default();
    assert_eq!(
        empty.push("[[]] [[  ]]"),
        vec![
            Segment::Text("[[]]".into()),
            Segment::Text(" ".into()),
            Segment::Text("[[  ]]".into())
        ]
    );
}

#[test]
fn malformed_concepts_remain_text() {
    let mut parser = MarkerParser::default();
    assert_eq!(
        parser.push("[[outer [[inner]] [[line\nbreak]]"),
        vec![
            Segment::Text("[[outer [[inner]]".into()),
            Segment::Text(" ".into()),
            Segment::Text("[[line\nbreak]]".into()),
        ]
    );

    let long = "x".repeat(MAX_CONCEPT_CHARS + 1);
    assert_eq!(
        parser.push(&format!("[[{long}]]")),
        vec![Segment::Text(format!("[[{long}]]"))]
    );
}

#[test]
fn ordinary_brackets_stream_without_delay() {
    let mut parser = MarkerParser::default();
    assert_eq!(
        parser.push("array[index] and ]"),
        vec![Segment::Text("array[index] and ]".into())]
    );
    assert_eq!(parser.push("["), Vec::<Segment>::new());
    assert_eq!(parser.finish(), vec![Segment::Text("[".into())]);
}
