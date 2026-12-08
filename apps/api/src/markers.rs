//! Reads [[concept]] markers while an AI answer arrives in small pieces.
//! A marker may span several chunks, so unfinished text stays in a buffer.
//! Malformed or unfinished markers are returned as text rather than silently discarded.

const MAX_CONCEPT_BYTES: usize = 480;
const MAX_CONCEPT_CHARS: usize = 120;

/// Either ordinary answer text or the contents of a complete concept marker.
#[derive(Debug, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Concept(String),
}

/// Remembers unfinished marker text between incoming provider chunks.
#[derive(Default)]
pub struct MarkerParser {
    buffer: String,
    in_concept: bool,
}

impl MarkerParser {
    /// Consumes another chunk, emitting complete segments and holding any unfinished marker.
    pub fn push(&mut self, chunk: &str) -> Vec<Segment> {
        self.buffer.push_str(chunk);
        let mut output = Vec::new();

        loop {
            if self.in_concept {
                if let Some(end) = self.buffer.find("]]") {
                    let raw = self.buffer[..end].to_owned();
                    self.buffer.drain(..end + 2);
                    self.in_concept = false;
                    let concept = raw.trim();
                    if concept.is_empty()
                        || concept.chars().count() > MAX_CONCEPT_CHARS
                        || concept.contains(['[', ']', '\n', '\r'])
                    {
                        output.push(Segment::Text(format!("[[{raw}]]")));
                    } else {
                        output.push(Segment::Concept(concept.to_owned()));
                    }
                    continue;
                }

                if self.buffer.len() > MAX_CONCEPT_BYTES {
                    output.push(Segment::Text(format!(
                        "[[{}",
                        std::mem::take(&mut self.buffer)
                    )));
                    self.in_concept = false;
                }
                break;
            }

            if let Some(start) = self.buffer.find("[[") {
                if start > 0 {
                    output.push(Segment::Text(self.buffer[..start].to_owned()));
                }
                self.buffer.drain(..start + 2);
                self.in_concept = true;
                continue;
            }

            // Keep one trailing bracket in case the next chunk starts with the second one.
            let keep = usize::from(self.buffer.ends_with('['));
            let emit_len = self.buffer.len() - keep;
            if emit_len > 0 {
                output.push(Segment::Text(self.buffer[..emit_len].to_owned()));
                self.buffer.drain(..emit_len);
            }
            break;
        }

        output
    }

    /// Flushes an unfinished marker as ordinary text when the answer stream ends.
    pub fn finish(self) -> Vec<Segment> {
        if self.buffer.is_empty() && !self.in_concept {
            return Vec::new();
        }
        let text = if self.in_concept {
            format!("[[{}", self.buffer)
        } else {
            self.buffer
        };
        vec![Segment::Text(text)]
    }
}

#[cfg(test)]
#[path = "tests/markers.rs"]
mod tests;
