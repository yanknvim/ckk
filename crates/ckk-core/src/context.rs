use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionContext {
    pub left: String,
    pub right: String,
}

/// Tracks committed text as a fallback when applications (e.g. Wayland terminals)
/// do not expose `surroundingText` via fcitx5.
#[derive(Debug, Clone)]
pub struct ContextTracker {
    ring_buffer: String,
    max_ring_chars: usize,
}

impl Default for ContextTracker {
    fn default() -> Self {
        Self::new(256)
    }
}

impl ContextTracker {
    pub fn new(max_ring_chars: usize) -> Self {
        Self {
            ring_buffer: String::new(),
            max_ring_chars,
        }
    }

    pub fn push_committed(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        // Reset on newline because a new line starts fresh sentence context.
        if let Some((_, after_nl)) = text.rsplit_once('\n') {
            self.ring_buffer.clear();
            self.ring_buffer.push_str(after_nl);
        } else {
            self.ring_buffer.push_str(text);
        }
        self.trim_ring();
    }

    pub fn pop_char(&mut self) {
        self.ring_buffer.pop();
    }

    pub fn reset(&mut self) {
        self.ring_buffer.clear();
    }

    pub fn resolve(
        &self,
        surrounding_left: Option<&str>,
        surrounding_right: Option<&str>,
        max_left_chars: usize,
        max_right_chars: usize,
    ) -> ConversionContext {
        let raw_left = surrounding_left.unwrap_or(&self.ring_buffer);
        let raw_right = if surrounding_left.is_some() {
            surrounding_right.unwrap_or("")
        } else {
            ""
        };

        ConversionContext {
            left: tail_chars(raw_left, max_left_chars),
            right: head_chars(raw_right, max_right_chars),
        }
    }

    fn trim_ring(&mut self) {
        let count = self.ring_buffer.chars().count();
        if count > self.max_ring_chars {
            let skip = count - self.max_ring_chars;
            if let Some((byte_idx, _)) = self.ring_buffer.char_indices().nth(skip) {
                self.ring_buffer.drain(..byte_idx);
            }
        }
    }
}

pub(crate) fn tail_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        s.chars().skip(count - max_chars).collect()
    }
}

fn head_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_surrounding_text_and_falls_back_to_ring_buffer() {
        let mut tracker = ContextTracker::new(64);
        tracker.push_committed("今日はいい");

        // Fallback when surrounding text is unavailable
        let ctx = tracker.resolve(None, None, 10, 10);
        assert_eq!(ctx.left, "今日はいい");
        assert_eq!(ctx.right, "");

        // Surrounding text takes priority (including right context)
        let ctx2 = tracker.resolve(Some("川にかかる"), Some("を渡る"), 10, 10);
        assert_eq!(ctx2.left, "川にかかる");
        assert_eq!(ctx2.right, "を渡る");
    }
}
