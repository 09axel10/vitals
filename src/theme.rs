//! Colours: the built-in dark set, or the light/dark mode and accent colour chosen in Windows.
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::*;

/// Where the colours come from. The numbers are what `vitals.ini` stores.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Source {
    #[default]
    Dark = 0,
    /// Windows' light or dark mode, with the accent on bars and charts.
    Windows = 1,
    /// The same, with the whole window in the accent colour.
    Full = 2,
}

impl Source {
    pub fn from_number(n: i32) -> Source {
        match n {
            1 => Source::Windows,
            2 => Source::Full,
            _ => Source::Dark,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub light: bool,
    pub page: u32,
    pub card: u32,
    pub ink: u32,
    pub dim: u32,
    pub grid: u32,
    pub main: u32,
    pub gpu: u32,
    pub warn: u32,
    pub hot: u32,
}

pub const DARK: Theme = Theme {
    light: false,
    page: 0x0b0b0b,
    card: 0x191919,
    ink: 0xefefef,
    dim: 0x9c9c9c,
    grid: 0x303030,
    main: 0x338ced,
    gpu: 0x00a888,
    warn: 0xfbb315,
    hot: 0xdc3c3d,
};

const LIGHT: Theme = Theme {
    light: true,
    page: 0xeeeeee,
    card: 0xfcfcfc,
    ink: 0x1b1b1b,
    dim: 0x5c5c5c,
    grid: 0xd8d8d8,
    main: 0x005fb8,
    gpu: 0x005fb8,
    warn: 0xc77700,
    hot: 0xc42b1c,
};

impl Theme {
    pub fn current(source: Source) -> Theme {
        if source == Source::Dark {
            return DARK;
        }
        let light = read::<4>(
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
        )
        .is_some_and(|v| v != [0; 4]);
        let palette = read::<32>(
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
            w!("AccentPalette"),
        );
        if source == Source::Full {
            Theme::full(light, palette)
        } else {
            Theme::windows(light, palette)
        }
    }

    /// The palette runs from lightest to darkest, four bytes (RGB and padding) each, with
    /// the accent itself fourth. Like Windows apps, use a lighter shade on dark and a darker one on light.
    fn windows(light: bool, palette: Option<[u8; 32]>) -> Theme {
        let mut t = if light { LIGHT } else { DARK };
        t.main = palette.map_or(t.main, |p| shade(&p, if light { 4 } else { 1 }));
        t.gpu = t.main;
        t
    }

    fn full(light: bool, palette: Option<[u8; 32]>) -> Theme {
        const WHITE: u32 = 0xffffff;
        let accent = palette.map_or(DARK.main, |p| shade(&p, 3));
        if light {
            let main = Theme::windows(true, palette).main;
            let (mut page, card) = (mix(accent, WHITE, 0.6), mix(accent, WHITE, 0.82));
            // Very dark accents need more white for the small text.
            while luminance(page) < 0.4 {
                page = mix(page, WHITE, 0.05);
            }
            return Theme { page, card, dim: 0x444444, grid: page, main, gpu: main, ..LIGHT };
        }
        // Bright accents such as yellow are darkened until white text reads well on them.
        let mut card = accent;
        while luminance(card) > 0.1 {
            card = mix(card, 0, 0.05);
        }
        let main = mix(accent, WHITE, 0.75);
        Theme {
            light,
            page: mix(card, 0, 0.35),
            card,
            ink: WHITE,
            dim: mix(card, WHITE, 0.78),
            grid: mix(card, WHITE, 0.22),
            main,
            gpu: main,
            warn: 0xffc83d,
            hot: 0xff8f85,
        }
    }
}

fn shade(palette: &[u8; 32], i: usize) -> u32 {
    u32::from_be_bytes([0, palette[i * 4], palette[i * 4 + 1], palette[i * 4 + 2]])
}
/// `a` moved towards `b` by `t`, from 0 to 1.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let part = |s: u32| {
        let (x, y) = ((a >> s & 0xff) as f32, (b >> s & 0xff) as f32);
        ((x + (y - x) * t) as u32) << s
    };
    part(16) | part(8) | part(0)
}
/// Brightness as the eye sees it, from 0 to 1 (the WCAG formula).
fn luminance(c: u32) -> f32 {
    let part = |s: u32| {
        let v = (c >> s & 0xff) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

/// A value of exactly `N` bytes from the current user's registry.
fn read<const N: usize>(key: PCWSTR, name: PCWSTR) -> Option<[u8; N]> {
    let mut buf = [0u8; N];
    let mut len = N as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_ANY, None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    };
    (r.0 == 0 && len as usize == N).then_some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_mode_and_accent() {
        let mut p = [0u8; 32];
        p[4..7].copy_from_slice(&[0x11, 0x22, 0x33]);
        p[16..19].copy_from_slice(&[0x44, 0x55, 0x66]);
        let (dark, light) = (Theme::windows(false, Some(p)), Theme::windows(true, Some(p)));
        assert_eq!((dark.main, dark.gpu, dark.page), (0x112233, 0x112233, DARK.page));
        assert_eq!((light.main, light.gpu, light.page), (0x445566, 0x445566, LIGHT.page));
        assert_eq!(Theme::windows(true, None).main, LIGHT.main);
        assert_eq!(Theme::current(Source::Dark), DARK);
    }

    #[test]
    fn full_color_stays_readable() {
        let contrast = |a, b| {
            let (x, y) = (luminance(a), luminance(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        // Blue, purple, yellow, lime, red, white, grey, black.
        for accent in [0x0078d4, 0x5b5fc7, 0xffff00, 0x00ff00, 0xe81123, 0xffffff, 0x767676, 0u32] {
            let mut p = [0u8; 32];
            for i in 0..8 {
                p[i * 4..i * 4 + 3].copy_from_slice(&accent.to_be_bytes()[1..]);
            }
            for light in [false, true] {
                let t = Theme::full(light, Some(p));
                assert_eq!(t.light, light);
                for back in [t.card, t.page] {
                    assert!(contrast(t.ink, back) >= 4.5, "{accent:06x} {light} ink");
                    assert!(contrast(t.dim, back) >= 4.0, "{accent:06x} {light} dim {}", contrast(t.dim, back));
                }
            }
        }
        for s in [Source::Dark, Source::Windows, Source::Full] {
            assert_eq!(Source::from_number(s as i32), s);
        }
    }
}
