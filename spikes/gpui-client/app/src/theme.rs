//! The shipping client's palette (`docs/design/ui-design-language.md`, values
//! from `apps/desktop/src/styles.css`). `theme.json` colours the kit's widgets;
//! `Tokens` holds the roles the kit has no name for.

use std::rc::Rc;

use gpui_kit::{
    component::{ActiveTheme as _, Theme, ThemeMode, ThemeSet, scroll::ScrollbarMode},
    *,
};

/// Colours as `0xrrggbb`; turn one into a colour with [`gpui_kit::rgb`].
pub struct Tokens {
    pub rail: u32,
    pub rail_item: u32,
    /// Menus and floating bubbles.
    pub raised: u32,
    /// Behind something switched on, with `primary` text.
    pub brand_weak: u32,
    /// Placeholders and the quietest text.
    pub faint: u32,
    /// The Home tile while it is selected.
    pub home: u32,
    /// Counts that want attention.
    pub mention: u32,
    pub unread: u32,
    pub success: u32,
    pub pill: u32,
    pub pill_text: u32,
    pub room_pill: u32,
    pub room_pill_text: u32,
    /// Background and letter of a person's or room's circle.
    avatars: [(u32, u32); 8],
    /// Background and letter of a space's square.
    spaces: [(u32, u32); 6],
}

const LIGHT: Tokens = Tokens {
    rail: 0xf7f8fa,
    rail_item: 0xe9ecf1,
    raised: 0xffffff,
    brand_weak: 0xe7f0fe,
    faint: 0x8a94a3,
    home: 0x0f8f83,
    mention: 0xe5484d,
    unread: 0x2d6fef,
    success: 0x1a9e6c,
    pill: 0xd4e4fe,
    pill_text: 0x1741a6,
    room_pill: 0xfdf1da,
    room_pill_text: 0x7a4f00,
    avatars: [
        (0xe5eeff, 0x1f4fbf),
        (0xd9f3ee, 0x0a6158),
        (0xf1efff, 0x5d26cd),
        (0xffecf0, 0x9f0850),
        (0xffefe4, 0x9b2200),
        (0xe0f8d9, 0x005f00),
        (0xfbf0d6, 0x7a5200),
        (0xe3e7ed, 0x46505e),
    ],
    spaces: [
        (0xe0f8d9, 0x005f00),
        (0xe3f5f8, 0x00548c),
        (0xfaeefb, 0x822198),
        (0xf1efff, 0x5d26cd),
        (0xffecf0, 0x9f0850),
        (0xffefe4, 0x9b2200),
    ],
};

const DARK: Tokens = Tokens {
    rail: 0x151719,
    rail_item: 0x23262b,
    raised: 0x292d34,
    brand_weak: 0x1b2942,
    faint: 0x5b6b82,
    home: 0x0f8f83,
    mention: 0xf2575c,
    unread: 0x5c8df6,
    success: 0x34b988,
    pill: 0x22365c,
    pill_text: 0xa6c4ff,
    room_pill: 0x362810,
    room_pill_text: 0xebb85e,
    avatars: [
        (0x0b2350, 0x8db3ff),
        (0x00302b, 0x4fc7b6),
        (0x22006a, 0xad9cfe),
        (0x450018, 0xfe84a2),
        (0x470000, 0xf6913d),
        (0x002600, 0x56c02c),
        (0x3a2800, 0xe0b45a),
        (0x262c36, 0xa7b2c2),
    ],
    spaces: [
        (0x002600, 0x56c02c),
        (0x001b4e, 0x21bacd),
        (0x37004e, 0xd991de),
        (0x22006a, 0xad9cfe),
        (0x450018, 0xfe84a2),
        (0x470000, 0xf6913d),
    ],
};

pub fn tokens(cx: &App) -> &'static Tokens {
    if cx.theme().is_dark() { &DARK } else { &LIGHT }
}

impl Tokens {
    /// The colours of a person or room; the same id has the same colours in
    /// the shipping client.
    pub fn avatar(&self, id: &str) -> (Rgba, Rgba) {
        let hash = id.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
            (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
        });
        let (back, letter) = self.avatars[(hash % 8) as usize];
        (rgb(back), rgb(letter))
    }

    pub fn space(&self, id: &str) -> (Rgba, Rgba) {
        let sum: u32 = id.encode_utf16().map(u32::from).sum();
        let (back, letter) = self.spaces[(sum % 6) as usize];
        (rgb(back), rgb(letter))
    }
}

/// Makes this palette the light and the dark theme of the kit. Call once,
/// after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    let set: ThemeSet =
        serde_json::from_str(include_str!("theme.json")).expect("the palette is part of the build");
    let mut themes = set.themes.into_iter().map(Rc::new);
    let (light, dark) = (themes.next(), themes.next());
    let mode = cx.theme().mode;
    Theme::update(cx, |theme| {
        if let Some(light) = light {
            theme.light_theme = light;
        }
        if let Some(dark) = dark {
            theme.dark_theme = dark;
        }
    });
    // Both, so that the one in use is applied whichever it was.
    let other = if mode == ThemeMode::Dark {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(other, None, cx);
    Theme::change(mode, None, cx);
    // As every scroll area of the system: shown while scrolling, or always
    // where the system is set to that (a Mac with a mouse).
    Theme::set_scrollbar_mode(
        match (cx.should_auto_hide_scrollbars(), cfg!(windows)) {
            (true, true) => ScrollbarMode::Hover,
            (true, false) => ScrollbarMode::Scrolling,
            (false, _) => ScrollbarMode::Always,
        },
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values computed with the shipping client's `avatarColorClass` and
    /// `elementAvatarColorIndex`.
    #[core::prelude::v1::test]
    fn colours_are_the_shipping_clients() {
        let index = |id: &str| {
            let colour = LIGHT.avatar(id).0;
            LIGHT.avatars.iter().position(|(b, _)| rgb(*b) == colour)
        };
        assert_eq!(index("@member-1:example.invalid"), Some(6));
        assert_eq!(index("!部屋:example.invalid"), Some(0));
        let space = LIGHT.space("!space:example.invalid").0;
        assert_eq!(space, rgb(LIGHT.spaces[4].0));
    }
}
