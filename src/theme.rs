use crate::store::ThemeKind;
use rayui::ffi::Color;
use rayui::theme::{mix, rgb, rgba, ColorScheme, Density, Theme};

pub fn build_theme(kind: ThemeKind, dynamic_accent: Option<Color>) -> Theme {
    let mut colors = match kind {
        ThemeKind::CrimsonPulse => ColorScheme {
            dark: true,
            background_top: rgb(0x19121b),
            background_bottom: rgb(0x0b0b10),
            surface: rgb(0x211b27),
            surface_variant: rgb(0x2e2536),
            outline: rgb(0x41354c),
            on_surface: rgb(0xf6f3f8),
            on_surface_variant: rgb(0xb4a7be),
            faint: rgb(0x746980),
            primary: rgb(0xe8284a),
            primary_bright: rgb(0xff8ca2),
            on_primary: rgb(0xffffff),
            error: rgb(0xff5964),
            success: rgb(0x3ddc97),
            warning: rgb(0xffaa3b),
            shadow: rgba(0x000000, 175),
            scrim: rgba(0x05050a, 195),
        },
        ThemeKind::AcidNeon => ColorScheme {
            dark: true,
            background_top: rgb(0x101923),
            background_bottom: rgb(0x070a0f),
            surface: rgb(0x16212e),
            surface_variant: rgb(0x203042),
            outline: rgb(0x2e445e),
            on_surface: rgb(0xf0f7ff),
            on_surface_variant: rgb(0x9cb3cc),
            faint: rgb(0x5e748d),
            primary: rgb(0x1ee6a8),
            primary_bright: rgb(0x8fffe0),
            on_primary: rgb(0x051412),
            error: rgb(0xff5d73),
            success: rgb(0x42f59b),
            warning: rgb(0xffc857),
            shadow: rgba(0x000000, 180),
            scrim: rgba(0x04070b, 195),
        },
        ThemeKind::VinylGold => ColorScheme {
            dark: true,
            background_top: rgb(0x1b1712),
            background_bottom: rgb(0x0c0a08),
            surface: rgb(0x252019),
            surface_variant: rgb(0x342c22),
            outline: rgb(0x4a3f30),
            on_surface: rgb(0xf8f3eb),
            on_surface_variant: rgb(0xc2b5a2),
            faint: rgb(0x7c7060),
            primary: rgb(0xf2b84b),
            primary_bright: rgb(0xffe09c),
            on_primary: rgb(0x161005),
            error: rgb(0xff6b5c),
            success: rgb(0x55d694),
            warning: rgb(0xffa630),
            shadow: rgba(0x000000, 175),
            scrim: rgba(0x080705, 190),
        },
        ThemeKind::MonolithLight => ColorScheme {
            dark: false,
            background_top: rgb(0xf5f5f7),
            background_bottom: rgb(0xe7e9ef),
            surface: rgb(0xffffff),
            surface_variant: rgb(0xedeff4),
            outline: rgb(0xd3d7e0),
            on_surface: rgb(0x15171e),
            on_surface_variant: rgb(0x585f6e),
            faint: rgb(0x979eab),
            primary: rgb(0xe6294b),
            primary_bright: rgb(0xff7890),
            on_primary: rgb(0xffffff),
            error: rgb(0xd93848),
            success: rgb(0x149e6b),
            warning: rgb(0xe07818),
            shadow: rgba(0x182032, 65),
            scrim: rgba(0x12151e, 120),
        },
    };

    if let Some(accent) = dynamic_accent {
        let blended = mix(colors.primary, accent, 0.58);
        colors = colors.with_primary(blended);
        if colors.dark {
            colors.background_top = mix(colors.background_top, accent, 0.14);
        }
    }

    Theme::with_colors(colors).with_density(Density::compact())
}
