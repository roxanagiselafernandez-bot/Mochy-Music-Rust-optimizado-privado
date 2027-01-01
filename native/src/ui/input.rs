// what the pointer did since the last frame, fed in from the window's events

#[derive(Default, Debug)]
pub struct Input {
    // where the pointer is in scene units, none while it's outside the window
    pub pointer: Option<(f32, f32)>,
    pub down: bool,
    // a finger is on the glass, even while it scrolls rather than presses
    pub touching: bool,
    // went down or came up since the last frame, and both at once is a quick click between frames
    pub pressed: bool,
    pub released: bool,
    // scene units to scroll right and down by, pixel for trackpads (one to one) and wheel for mice (smoothed)
    pub wheel_x: f32,
    pub wheel: f32,
    pub scroll_x_direct: f32,
    pub scroll_direct: f32,
    // unscaled pixel deltas from a trackpad, so swipe-back only reads gestures and keeps its physical travel
    pub swipe_x: f32,
    pub swipe_y: f32,
    // a right click (or a two-finger click, or ctrl-click on a mac) since the last frame, for menus
    pub secondary: bool,
    // the mouse's own back button since the last frame
    pub back: bool,
    // keyboard input since the last frame, used when a text field has focus
    pub typed: String,
    pub backspace: bool,
    // how many letters that takes back, when a phone's keyboard fixes a whole word at once; 0 is one, like a key
    pub backspaces: usize,
    pub delete: bool,
    // how many letters the text cursor walks, isize::MIN and MAX for the ends
    pub caret_by: isize,
    pub enter: bool,
    pub escape: bool,
    pub paste: bool,
    pub select_all: bool,
    pub copy: bool,
    pub cut: bool,
}

impl Input {
    pub fn moved(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
    }

    pub fn left(&mut self) {
        self.pointer = None;
    }

    pub fn button(&mut self, down: bool) {
        if down && !self.down {
            self.pressed = true;
        }
        if !down && self.down {
            self.released = true;
        }
        self.down = down;
    }

    pub fn scrolled(&mut self, dx: f32, dy: f32, direct: bool) {
        if direct {
            self.scroll_x_direct += dx;
            self.scroll_direct += dy;
        } else {
            self.wheel_x += dx;
            self.wheel += dy;
        }
    }

    pub fn swiped(&mut self, dx: f32, dy: f32) {
        self.swipe_x += dx;
        self.swipe_y += dy;
    }

    // combined horizontal scroll delta this frame, for gestures like turning the hero
    pub fn raw_scroll_x(&self) -> f32 {
        self.scroll_x_direct + self.wheel_x
    }

    pub fn raw_scroll_y(&self) -> f32 {
        self.scroll_direct + self.wheel
    }

    pub(crate) fn end_frame(&mut self) {
        self.secondary = false;
        self.back = false;
        self.pressed = false;
        self.released = false;
        self.wheel_x = 0.0;
        self.wheel = 0.0;
        self.scroll_x_direct = 0.0;
        self.scroll_direct = 0.0;
        self.swipe_x = 0.0;
        self.swipe_y = 0.0;
        self.typed.clear();
        self.backspace = false;
        self.backspaces = 0;
        self.delete = false;
        self.caret_by = 0;
        self.enter = false;
        self.escape = false;
        self.paste = false;
        self.select_all = false;
        self.copy = false;
        self.cut = false;
    }
}

// the first stretch of what a phone's keyboard wrote that one frame can take, as letters to take back, text, and whether enter ends it, then the rest
#[cfg(any(target_os = "android", test))]
pub(crate) fn next_step(typed: &str) -> Option<((usize, String, bool), &str)> {
    if typed.is_empty() {
        return None;
    }
    let after = typed.trim_start_matches('\u{8}');
    let back = typed.len() - after.len();
    let end = after.find(['\u{8}', '\n']).unwrap_or(after.len());
    let (text, rest) = after.split_at(end);
    let enter = rest.starts_with('\n');
    Some(((back, text.to_string(), enter), if enter { &rest[1..] } else { rest }))
}

#[cfg(test)]
mod tests {
    use super::next_step;

    #[test]
    fn a_keyboard_fix_and_an_enter_come_out_in_order() {
        let (first, rest) = next_step("\u{8}\u{8}hé\nmás").unwrap();
        assert_eq!(first, (2, "hé".to_string(), true));
        let (second, rest) = next_step(rest).unwrap();
        assert_eq!(second, (0, "más".to_string(), false));
        assert!(next_step(rest).is_none());
        let (fix, rest) = next_step("a\u{8}b").unwrap();
        assert_eq!((fix, rest), ((0, "a".to_string(), false), "\u{8}b"));
    }
}
