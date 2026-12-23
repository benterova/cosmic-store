// Copyright 2023 System76 <info@system76.com>
// SPDX-License-Identifier: GPL-3.0-only

use crate::fl;
use crate::nav::Category;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, bitcode::Decode, bitcode::Encode)]
pub enum ExplorePage {
    EditorsChoice,
    PopularApps,
    MadeForCosmic,
    NewApps,
    RecentlyUpdated,
    DevelopmentTools,
    ScientificTools,
    ProductivityApps,
    GraphicsAndPhotographyTools,
    SocialNetworkingApps,
    Games,
    MusicAndVideoApps,
    AppsForLearning,
    Utilities,
    // Start page of the tablet layout
    TabletWatch,
    TabletRead,
    TabletRemote,
    TabletDraw,
    TabletPlay,
}

impl ExplorePage {
    pub fn all() -> &'static [Self] {
        &[
            Self::EditorsChoice,
            Self::PopularApps,
            Self::MadeForCosmic,
            //TODO: Self::NewApps,
            Self::RecentlyUpdated,
            Self::DevelopmentTools,
            Self::ScientificTools,
            Self::ProductivityApps,
            Self::GraphicsAndPhotographyTools,
            Self::SocialNetworkingApps,
            Self::Games,
            Self::MusicAndVideoApps,
            Self::AppsForLearning,
            Self::Utilities,
        ]
    }

    /// Sections of the start page in the tablet layout
    pub fn tablet() -> &'static [Self] {
        &[
            Self::TabletWatch,
            Self::TabletRead,
            Self::TabletRemote,
            Self::TabletDraw,
            Self::TabletPlay,
            Self::PopularApps,
        ]
    }

    /// Hand-picked applications that work well with a finger or a pen and exist for aarch64 on Flathub. Most of them
    /// share two runtimes (KDE and freedesktop), which keeps the space they need together small.
    pub fn picks(&self) -> &'static [&'static str] {
        match self {
            Self::TabletWatch => &[
                "org.kde.haruna",
                "org.jellyfin.JellyfinDesktop",
                "io.freetubeapp.FreeTube",
                "org.kde.kasts",
                "org.kde.elisa",
                "com.stremio.Stremio",
                "de.haeckerfelix.Shortwave",
                "org.videolan.VLC",
                "tv.kodi.Kodi",
            ],
            Self::TabletRead => &[
                "org.kde.arianna",
                "org.kde.okular",
                "app.opencomic.OpenComic",
                "com.github.johnfactotum.Foliate",
                "info.febvre.Komikku",
                "org.kiwix.desktop",
                "io.gitlab.news_flash.NewsFlash",
                "com.calibre_ebook.calibre",
            ],
            Self::TabletRemote => &[
                "com.moonlight_stream.Moonlight",
                "org.kde.krdc",
                "org.remmina.Remmina",
                "com.rustdesk.RustDesk",
                "org.localsend.localsend_app",
                "org.onlyoffice.desktopeditors",
            ],
            Self::TabletDraw => &[
                "com.github.flxzt.rnote",
                "org.kde.krita",
                "com.github.xournalpp.xournalpp",
                "org.kde.drawy",
                "net.drawpile.drawpile",
                "org.mypaint.MyPaint",
                "org.inkscape.Inkscape",
            ],
            Self::TabletPlay => &[
                "org.kde.kpat",
                "uk.org.greenend.chiark.sgtatham.puzzles",
                "org.kde.ksudoku",
                "com.shatteredpixel.shatteredpixeldungeon",
                "org.kde.kblocks",
                "org.kde.kmahjongg",
                "io.openrct2.OpenRCT2",
                "org.scummvm.ScummVM",
            ],
            _ => &[],
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::EditorsChoice => fl!("editors-choice"),
            Self::PopularApps => fl!("popular-apps"),
            Self::MadeForCosmic => fl!("made-for-cosmic"),
            Self::NewApps => fl!("new-apps"),
            Self::RecentlyUpdated => fl!("recently-updated"),
            Self::DevelopmentTools => fl!("development-tools"),
            Self::ScientificTools => fl!("scientific-tools"),
            Self::ProductivityApps => fl!("productivity-apps"),
            Self::GraphicsAndPhotographyTools => fl!("graphics-and-photography-tools"),
            Self::SocialNetworkingApps => fl!("social-networking-apps"),
            Self::Games => fl!("games"),
            Self::MusicAndVideoApps => fl!("music-and-video-apps"),
            Self::AppsForLearning => fl!("apps-for-learning"),
            Self::Utilities => fl!("utilities"),
            Self::TabletWatch => fl!("tablet-watch"),
            Self::TabletRead => fl!("tablet-read"),
            Self::TabletRemote => fl!("tablet-remote"),
            Self::TabletDraw => fl!("tablet-draw"),
            Self::TabletPlay => fl!("tablet-play"),
        }
    }

    pub fn categories(&self) -> &'static [Category] {
        match self {
            Self::DevelopmentTools => &[Category::Development],
            Self::ScientificTools => &[Category::Science],
            Self::ProductivityApps => &[Category::Office],
            Self::GraphicsAndPhotographyTools => &[Category::Graphics],
            Self::SocialNetworkingApps => &[Category::Network],
            Self::Games => &[Category::Game],
            Self::MusicAndVideoApps => &[Category::AudioVideo],
            Self::AppsForLearning => &[Category::Education],
            Self::Utilities => &[Category::Settings, Category::System, Category::Utility],
            _ => &[],
        }
    }
}
