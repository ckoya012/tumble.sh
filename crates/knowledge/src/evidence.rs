//! Question-focused evidence units. Never return a chopped byte/character prefix.
use std::collections::HashSet;

/// Words too common in questions to say anything about relevance.
const STOPWORDS: [&str; 30] = [
    "about", "and", "are", "can", "could", "does", "explain", "for", "from", "have", "how", "into",
    "please", "should", "that", "the", "their", "there", "these", "this", "those", "was", "were",
    "what", "which", "why", "will", "with", "would", "your",
];

pub(crate) fn terms(text: &str) -> HashSet<String> {
    let mut result = HashSet::new();
    // Lowercase into one reused buffer and allocate only for words not yet in the set;
    // repeated words dominate real passages.
    let mut word = String::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        word.clear();
        if raw.is_ascii() {
            word.extend(raw.chars().map(|c| c.to_ascii_lowercase()));
        } else {
            word.push_str(&raw.to_lowercase());
        }
        if word.len() > 4 && word.ends_with('s') {
            word.pop();
        }
        if word.chars().count() >= 3
            && STOPWORDS.binary_search(&word.as_str()).is_err()
            && !result.contains(word.as_str())
        {
            result.insert(word.clone());
        }
    }
    result
}
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_fence(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

pub(crate) fn paragraphs(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut block = String::new();
    let mut fence: Option<char> = None;
    // A chunk can start or end inside a code block that was split across chunks. Its fences
    // then do not pair up, so a closing fence would read as an opener and hide all the prose
    // after it. Without pairs, split on blank lines only.
    let paired = text.lines().filter(|line| is_fence(line)).count() % 2 == 0;
    for line in text.lines() {
        let trimmed = line.trim();
        if paired && is_fence(line) {
            let marker = trimmed.chars().next().unwrap();
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
        }
        if trimmed.is_empty() && fence.is_none() {
            if !block.trim().is_empty() {
                result.push(block.trim().to_owned());
                block.clear();
            }
        } else {
            block.push_str(line);
            block.push('\n');
        }
    }
    if fence.is_none() && !block.trim().is_empty() {
        result.push(block.trim().to_owned());
    }
    result
}
fn windows(text: &str, budget: usize) -> Vec<String> {
    if text.len() <= budget {
        return vec![text.to_owned()];
    }
    if text.trim_start().starts_with("```") || text.trim_start().starts_with("~~~") {
        return Vec::new();
    }
    let mut ends = Vec::new();
    for (offset, c) in text.char_indices() {
        let end = offset + c.len_utf8();
        if ".!?。！？".contains(c)
            && ("。！？".contains(c) || text[end..].chars().next().is_none_or(char::is_whitespace))
        {
            ends.push(end);
        }
    }
    // `ends` is ascending, so the longest window from `start` is the last end within budget.
    let mut output = Vec::new();
    for start in std::iter::once(0).chain(ends.iter().copied()) {
        let fits = ends.partition_point(|end| *end <= start + budget);
        let Some(&end) = ends[..fits].last().filter(|end| **end > start) else {
            continue;
        };
        let window = text[start..end].trim();
        if !window.is_empty() {
            output.push(window.to_owned());
        }
    }
    output
}
pub(crate) fn best_piece(
    candidates: &[String],
    query: &HashSet<String>,
    seen: &[String],
    budget: usize,
) -> Option<String> {
    let priors: Vec<(String, HashSet<String>)> =
        seen.iter().map(|s| (normalized(s), terms(s))).collect();
    let covered: HashSet<&String> = priors.iter().flat_map(|(_, words)| words).collect();
    let mut best = None;
    let mut best_score = None;
    for candidate in candidates {
        for piece in windows(candidate, budget) {
            let words = terms(&piece);
            let (overlap, novel) =
                words
                    .intersection(query)
                    .fold((0, 0), |(overlap, novel), word| {
                        (overlap + 1, novel + usize::from(!covered.contains(word)))
                    });
            let score = (novel * 2 + overlap, overlap);
            // Only a strictly better piece can win, so skip the costlier duplicate check otherwise.
            if best_score.is_some_and(|previous| score <= previous) {
                continue;
            }
            let normalized_piece = normalized(&piece);
            if priors.iter().any(|(prior, other)| {
                if prior.contains(&normalized_piece) || normalized_piece.contains(prior) {
                    return true;
                }
                let intersection = words.intersection(other).count();
                let union = words.len() + other.len() - intersection;
                union > 0 && intersection * 10 >= union * 8
            }) {
                continue;
            }
            best_score = Some(score);
            best = Some(piece);
        }
    }
    best
}

#[cfg(test)]
#[path = "tests/evidence.rs"]
mod tests;
