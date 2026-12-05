use graphite_ui::theme::{self, Palette, PaletteSource, ThemeSpec};

#[test]
fn an_installed_spec_replaces_the_defaults_once() {
    let light = PaletteSource {
        accent: [0x7a3fb0, 0x66339a, 0x5a2d8a],
        ..PaletteSource::LIGHT
    };
    let spec = ThemeSpec {
        light,
        mono_families: &["Not Installed Mono"],
        ..ThemeSpec::default()
    };
    assert!(theme::install(spec));
    assert_eq!(theme::palette().accent, Palette::new(&light).accent);
    assert_eq!(theme::mono_family().as_ref(), "Not Installed Mono");
    assert!(!theme::install(ThemeSpec::default()));
    assert_eq!(theme::palette().accent, Palette::new(&light).accent);
}
