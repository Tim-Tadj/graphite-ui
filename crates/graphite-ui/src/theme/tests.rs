use super::*;
use gpui_kit::{Hsla, rgb};

#[test]
fn contrast_matches_wcag_ratios() {
    let (black, white, grey): (Hsla, Hsla, Hsla) = (
        rgb(0x000000).into(),
        rgb(0xffffff).into(),
        rgb(0x767676).into(),
    );
    for (name, a, b, ratio) in [
        ("black on white", black, white, 21.),
        ("white on black", white, black, 21.),
        ("white on white", white, white, 1.),
        ("grey 767676 on white", grey, white, 4.54),
    ] {
        let got = contrast(a, b);
        assert!((got - ratio).abs() < 0.01, "{name}: {got:.3} != {ratio}");
    }
}

#[test]
fn categorical_and_danger_meet_contrast_targets() {
    for (theme, p) in [
        ("light", Palette::new(&PaletteSource::LIGHT)),
        ("dark", Palette::new(&PaletteSource::DARK)),
        ("high light", Palette::high_contrast(false)),
        ("high dark", Palette::high_contrast(true)),
    ] {
        for ground in [p.background, p.surface] {
            for (i, colour) in p.categorical.into_iter().enumerate() {
                let ratio = contrast(colour, ground);
                assert!(ratio >= 3.0, "{theme} categorical {i}: {ratio:.2} < 3");
            }
            let ratio = contrast(p.danger.solid, ground);
            assert!(ratio >= 4.5, "{theme} danger: {ratio:.2} < 4.5");
        }
    }
}

#[test]
fn text_pairs_meet_contrast_targets() {
    for (theme, p, high) in [
        ("light", Palette::new(&PaletteSource::LIGHT), false),
        ("dark", Palette::new(&PaletteSource::DARK), false),
        ("high light", Palette::high_contrast(false), true),
        ("high dark", Palette::high_contrast(true), true),
    ] {
        let mut pairs = vec![
            ("on accent", p.on_accent, p.accent, 4.5),
            ("on accent hover", p.on_accent, p.accent_hover, 4.5),
            ("on danger", p.on_accent, p.danger.solid, 4.5),
            ("accent on surface", p.accent, p.surface, 4.5),
            ("faint on surface", p.faint, p.surface, 3.0),
            ("cursor on selected row", p.accent, p.row_selected, 3.0),
            ("danger on surface", p.danger.solid, p.surface, 3.0),
        ];
        for (name, ground) in [
            ("background", p.background),
            ("surface", p.surface),
            ("sunken", p.sunken),
            ("hover", p.hover),
            ("pressed", p.pressed),
            ("selected", p.selected),
            ("selected row", p.row_selected),
            ("inactive selected row", p.row_inactive),
            ("striped row", p.row_stripe),
        ] {
            pairs.push((name, p.text, ground, 4.5));
            pairs.push((name, p.muted, ground, 4.5));
        }
        for tone in [
            Tone::Neutral,
            Tone::Info,
            Tone::Success,
            Tone::Warning,
            Tone::Danger,
        ] {
            let colors = p.tone(tone);
            pairs.push(("tone text on tint", colors.text, colors.tint, 4.5));
            pairs.push(("tone text on surface", colors.text, p.surface, 4.5));
            pairs.push(("tone solid on surface", colors.solid, p.surface, 3.0));
        }
        if high {
            pairs.push(("text on surface", p.text, p.surface, 7.0));
            pairs.push(("muted on surface", p.muted, p.surface, 7.0));
            pairs.push(("border on surface", p.border, p.surface, 3.0));
            pairs.push(("border on hover", p.border, p.hover, 3.0));
            pairs.push(("focus ring on surface", p.accent, p.surface, 3.0));
        }
        for (name, fg, bg, minimum) in pairs {
            let ratio = contrast(fg, bg);
            assert!(ratio >= minimum, "{theme} {name}: {ratio:.2} < {minimum}");
        }
    }
}

#[test]
fn seeds_derive_palettes() {
    let purple = Seeds {
        accent: 0x7a3fb0,
        ..Seeds::DEFAULT
    };
    for (name, seeds, dark, check) in [
        ("default light", Seeds::DEFAULT, false, PaletteSource::LIGHT),
        ("default dark", Seeds::DEFAULT, true, PaletteSource::DARK),
        ("purple light", purple, false, PaletteSource::LIGHT),
        ("purple dark", purple, true, PaletteSource::DARK),
    ] {
        let derived = PaletteSource::from_seeds(&seeds, dark);
        let neutrals = |s: &PaletteSource| (s.background, s.surface, s.border, s.text, s.tones);
        assert_eq!(neutrals(&derived), neutrals(&check), "{name}");
        assert_eq!(derived == check, seeds == Seeds::DEFAULT, "{name}");
        let hue = |hex| to_hsl(hex)[0];
        let shift = hue(derived.accent[0]) - hue(check.accent[0]);
        let expected = hue(seeds.accent) - hue(Seeds::DEFAULT.accent);
        assert!((shift - expected).abs() < 1., "{name}: hue moved {shift}");
    }
}

#[test]
fn density_and_scale_resolve_metrics() {
    for (density, scale, control, s8, icon) in [
        (Density::Regular, 1., 28., 8., 16.),
        (Density::Compact, 1., 24., 7., 16.),
        (Density::Comfortable, 1., 32., 9., 16.),
        (Density::Regular, 1.5, 42., 12., 24.),
    ] {
        let m = Metrics::DEFAULT.resolve(density, scale);
        assert_eq!(
            (m.control, m.s8, m.icon),
            (control, s8, icon),
            "{density:?} {scale}"
        );
    }
}

#[test]
fn theme_files_layer_over_a_base() {
    let d = ThemeSpec::default();
    let purple = ThemeSpec::from_seeds(Seeds {
        accent: 0x7a3fb0,
        ..Seeds::DEFAULT
    });
    let with = |edit: fn(&mut ThemeSpec)| {
        let mut spec = d;
        edit(&mut spec);
        spec
    };
    let saved = with(|s| {
        s.density = Density::Compact;
        s.metrics.radius = 3.;
        s.components.table.row = Some(22.);
        s.components.scrollbar = crate::ScrollbarStyle::classic();
        s.typography.ui_families = &["Inter"];
    });
    for (name, text, base, expected) in [
        ("empty", String::new(), d, d),
        ("empty over seeds", String::new(), purple, purple),
        (
            "one metric",
            "[metrics]
radius = 2"
                .into(),
            d,
            with(|s| s.metrics.radius = 2.),
        ),
        (
            "integer as float",
            "ui_scale = 2".into(),
            d,
            with(|s| s.ui_scale = 2.),
        ),
        (
            "density",
            "density = \"compact\"".into(),
            d,
            with(|s| s.density = Density::Compact),
        ),
        (
            "contrast",
            "contrast = \"high\"".into(),
            d,
            with(|s| s.contrast = Contrast::High),
        ),
        (
            "seeds",
            "[seeds]
accent = \"#7a3fb0\""
                .into(),
            d,
            purple,
        ),
        (
            "one colour",
            "[light]
accent = \"#ff0000\""
                .into(),
            d,
            with(|s| s.light.accent = rgb(0xff0000).into()),
        ),
        (
            "component token",
            "[components.button]
radius = 0"
                .into(),
            d,
            with(|s| s.components.button.radius = Some(0.)),
        ),
        (
            "scrollbar style",
            "[components.scrollbar]
placement = \"reserved\"
visibility = \"on_hover\""
                .into(),
            d,
            with(|s| {
                s.components.scrollbar.placement = Some(crate::ScrollbarPlacement::Reserved);
                s.components.scrollbar.visibility = Some(crate::ScrollbarVisibility::OnHover);
            }),
        ),
        (
            "motion in ms",
            "[motion]
fast = 0"
                .into(),
            d,
            with(|s| s.motion.fast = std::time::Duration::ZERO),
        ),
        ("saved file", to_toml(&saved), d, saved),
    ] {
        assert_eq!(parse(&text, base), Ok(expected), "{name}");
    }
}

#[test]
fn bad_theme_files_report_errors() {
    for (name, text, mentions) in [
        ("syntax", "[metrics", ""),
        (
            "unknown key",
            "[metrics]
radiuss = 2",
            "radiuss",
        ),
        (
            "unknown section",
            "[metric]
radius = 2",
            "metric",
        ),
        (
            "wrong type",
            "[metrics]
radius = \"big\"",
            "big",
        ),
        (
            "bad colour",
            "[light]
accent = \"#zz0000\"",
            "#zz0000",
        ),
        (
            "short colour",
            "[dark]
text = \"#fff\"",
            "#fff",
        ),
        (
            "unknown seed",
            "[seeds]
brand = \"#7a3fb0\"",
            "brand",
        ),
        ("unknown density", "density = \"tiny\"", "tiny"),
    ] {
        let error = parse(text, ThemeSpec::default()).expect_err(name);
        assert!(error.message.contains(mentions), "{name}: {error}");
    }
    let missing = load("no/such/theme.toml", ThemeSpec::default()).expect_err("missing");
    assert!(missing.path.is_some(), "{missing}");
}

#[test]
fn scopes_nest_and_restore() {
    let red: Hsla = rgb(0xff0000).into();
    let outer = (
        metrics().control,
        components().button.height,
        palette().accent,
    );
    scope::layered(
        |s| s.density = Density::Compact,
        || {
            assert_eq!((metrics().control, components().button.height), (24., 24.));
            scope::layered(
                |s| {
                    s.light.accent = red;
                    s.components.button.height = Some(40.);
                },
                || {
                    assert_eq!(palette().accent, red, "inner accent");
                    assert_eq!(metrics().control, 24., "outer density kept");
                    assert_eq!(components().button.height, 34., "token follows density");
                },
            );
            assert_ne!(palette().accent, red, "inner scope restored");
        },
    );
    let after = (
        metrics().control,
        components().button.height,
        palette().accent,
    );
    assert_eq!(after, outer, "outer scope restored");
}
