//! The two icons the library's own set lacks. Register them with
//! `Assets::default().with(MediaGlyph::ASSETS)`.
graphite_ui::icon_set! {
    /// Icons of the player's volume control.
    pub enum MediaGlyph {
        embedded "media" {
            Volume => "speaker-high",
            Muted => "speaker-slash",
        }
    }
}
