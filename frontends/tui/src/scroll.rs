//! Track transcript scrolling while optionally following the newest output.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollState {
    offset: u16,
    max_offset: u16,
    follow_tail: bool,
}

impl ScrollState {
    pub fn new() -> Self {
        Self {
            follow_tail: true,
            ..Self::default()
        }
    }

    pub fn update_bounds(&mut self, content_lines: usize, viewport_height: u16) {
        let max_offset = content_lines.saturating_sub(usize::from(viewport_height));
        self.max_offset = u16::try_from(max_offset).unwrap_or(u16::MAX);
        if self.follow_tail {
            self.offset = self.max_offset;
        } else {
            self.offset = self.offset.min(self.max_offset);
        }
    }

    pub fn scroll_up(&mut self, amount: u16) {
        self.offset = self.offset.saturating_sub(amount);
        self.follow_tail = self.offset == self.max_offset;
    }

    pub fn scroll_down(&mut self, amount: u16) {
        self.offset = self.offset.saturating_add(amount).min(self.max_offset);
        self.follow_tail = self.offset == self.max_offset;
    }

    pub fn offset(&self) -> u16 {
        self.offset
    }

    #[cfg(test)]
    fn follows_tail(&self) -> bool {
        self.follow_tail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_new_content_until_scrolled_up_then_clamps_to_bounds() {
        let mut scroll = ScrollState::new();
        scroll.update_bounds(30, 10);
        assert_eq!(scroll.offset(), 20);
        assert!(scroll.follows_tail());

        scroll.scroll_up(5);
        assert_eq!(scroll.offset(), 15);
        assert!(!scroll.follows_tail());

        scroll.update_bounds(40, 10);
        assert_eq!(scroll.offset(), 15);
        scroll.scroll_down(u16::MAX);
        assert_eq!(scroll.offset(), 30);
        assert!(scroll.follows_tail());
    }
}
