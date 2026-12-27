//! Makes KDE draw faster on computers without a GPU. The session preloads this into KWin alone.
//!
//! KWin draws everything twice: once for its virtual screen, which nobody can see, and once for the program that shares
//! that screen. Both start from the windows, so the second does not need the first. This leaves out the first.

#[cfg(target_os = "linux")]
mod gl;

use std::collections::{HashMap, HashSet};

/// Which pictures KWin draws into. OpenGL counts them for each context.
#[derive(Default)]
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
struct Pictures {
    context: usize,
    texture: u32,
    /// Textures in memory that can be passed on, as for screens and for sharing them. Everything else KWin draws, such as
    /// for effects, is only for itself.
    passable: HashSet<u32>,
    known: HashMap<(usize, u32), Picture>,
    current: u32,
    /// The one that was finished last. What happens next tells what it is for.
    ended: Option<u32>,
    /// There is a picture that others get.
    shared: bool,
    /// Something read a picture that is thought to be unseen.
    wrong: bool,
}

#[derive(Default)]
struct Picture {
    texture: u32,
    /// How often KWin waited until it was drawn, because another program gets it then, and how often not. The latter
    /// happens once with every new picture. When just the mouse pointer has moved, KWin also waits after drawing what
    /// nobody sees.
    waited: u32,
    unseen: u32,
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
impl Picture {
    fn is_unseen(&self) -> bool {
        self.unseen >= SURE
    }
}

/// How often KWin has to treat a picture as one that nobody sees.
const SURE: u32 = 8;

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
impl Pictures {
    fn use_context(&mut self, context: usize) {
        if context != self.context {
            (self.context, self.current, self.ended) = (context, 0, None);
        }
    }

    fn passable(&mut self) {
        self.passable.insert(self.texture);
    }

    fn attach(&mut self, texture: u32) {
        let key = (self.context, self.current);
        if self.current != 0 && self.passable.contains(&texture) {
            self.known.insert(key, Picture { texture, ..Default::default() });
        } else {
            self.known.remove(&key);
        }
    }

    fn draw_into(&mut self, picture: u32) {
        if picture == 0 {
            if self.current != 0 {
                self.ended = Some(self.current);
            }
        } else if let Some(p) = self.ended.take().and_then(|e| self.known.get_mut(&(self.context, e))) {
            p.unseen += 1;
        }
        self.current = picture;
    }

    fn finish(&mut self) {
        if let Some(p) = self.ended.take().and_then(|e| self.known.get_mut(&(self.context, e))) {
            p.waited += 1;
            self.shared |= p.waited >= SURE && !p.is_unseen();
        }
    }

    /// The picture leaves by way of ordinary memory.
    fn read(&mut self) {
        self.shared = true;
        self.check(|s, k, _| *k == (s.context, s.current));
    }

    fn bind(&mut self, texture: u32) {
        self.texture = texture;
        if self.current != 0 {
            self.check(|s, k, p| p.texture == texture && *k != (s.context, s.current));
        }
    }

    fn check(&mut self, reads: impl Fn(&Self, &(usize, u32), &Picture) -> bool) {
        self.wrong |= self.known.iter().any(|(k, p)| p.unseen > 0 && reads(self, k, p));
    }

    /// Whether nobody will see what is drawn now.
    fn skip(&self) -> bool {
        self.shared && !self.wrong && self.known.get(&(self.context, self.current)).is_some_and(|p| p.is_unseen())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 is the screen, 2 what is shared, and 3 belongs to an effect.
    fn kwin() -> Pictures {
        let mut p = Pictures::default();
        p.use_context(7);
        for i in 1..=3 {
            p.bind(10 + i);
            if i < 3 {
                p.passable();
            }
            p.draw_into(i);
            p.attach(10 + i);
            p.draw_into(0);
        }
        p
    }

    fn frame(p: &mut Pictures) -> [bool; 3] {
        p.draw_into(3);
        let effect = p.skip();
        p.draw_into(1);
        p.bind(13);
        let screen = p.skip();
        p.draw_into(0);
        p.draw_into(2);
        p.bind(13);
        let shared = p.skip();
        p.draw_into(0);
        p.finish();
        [screen, shared, effect]
    }

    #[test]
    fn only_the_unseen_screen_is_left_out() {
        let mut p = kwin();
        for _ in 0..SURE {
            assert_eq!(frame(&mut p), [false; 3]);
        }
        // Only the mouse pointer
        for _ in 0..100 {
            p.draw_into(1);
            p.draw_into(0);
            p.finish();
        }
        assert_eq!(frame(&mut p), [true, false, false]);
        // The same number in another context is another picture.
        p.use_context(8);
        p.draw_into(1);
        assert!(!p.skip());
    }

    #[test]
    fn a_screen_that_is_read_is_drawn() {
        let mut p = kwin();
        for _ in 0..=SURE {
            frame(&mut p);
        }
        p.draw_into(2);
        p.bind(11);
        assert_eq!(frame(&mut p), [false; 3]);

        let mut p = kwin();
        for _ in 0..=SURE {
            frame(&mut p);
        }
        p.draw_into(1);
        p.read();
        assert_eq!(frame(&mut p), [false; 3]);
    }

    #[test]
    fn a_screen_is_drawn_while_nothing_is_shared() {
        let mut p = kwin();
        for _ in 0..20 {
            p.draw_into(1);
            assert!(!p.skip());
            p.draw_into(0);
        }
    }
}
