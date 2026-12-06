//! The real logo of every store entry, shipped inside the binary.
//!
//! A store should show an app's artwork whether or not that app is already installed and
//! whatever icon theme the desktop uses, so these pictures travel with LuminaHub instead of
//! being looked up on the machine. Generated from `web/icons/`, sorted by id.

pub static BUILTIN_ICONS: &[(&str, &[u8], &str)] = &[
    ("android-studio", include_bytes!("../web/icons/android-studio.png"), "image/png"),
    ("audacity", include_bytes!("../web/icons/audacity.png"), "image/png"),
    ("bitwarden", include_bytes!("../web/icons/bitwarden.png"), "image/png"),
    ("blender", include_bytes!("../web/icons/blender.png"), "image/png"),
    ("bottles", include_bytes!("../web/icons/bottles.png"), "image/png"),
    ("brave", include_bytes!("../web/icons/brave.png"), "image/png"),
    ("celluloid", include_bytes!("../web/icons/celluloid.png"), "image/png"),
    ("chromium", include_bytes!("../web/icons/chromium.png"), "image/png"),
    ("code", include_bytes!("../web/icons/code.png"), "image/png"),
    ("darktable", include_bytes!("../web/icons/darktable.png"), "image/png"),
    ("dbeaver", include_bytes!("../web/icons/dbeaver.png"), "image/png"),
    ("discord", include_bytes!("../web/icons/discord.png"), "image/png"),
    ("element", include_bytes!("../web/icons/element.png"), "image/png"),
    ("extension-manager", include_bytes!("../web/icons/extension-manager.png"), "image/png"),
    ("filezilla", include_bytes!("../web/icons/filezilla.png"), "image/png"),
    ("firefox", include_bytes!("../web/icons/firefox.png"), "image/png"),
    ("flatseal", include_bytes!("../web/icons/flatseal.png"), "image/png"),
    ("gimp", include_bytes!("../web/icons/gimp.png"), "image/png"),
    ("git", include_bytes!("../web/icons/git.png"), "image/png"),
    ("gnome-calendar", include_bytes!("../web/icons/gnome-calendar.png"), "image/png"),
    ("gnucash", include_bytes!("../web/icons/gnucash.png"), "image/png"),
    ("godot", include_bytes!("../web/icons/godot.png"), "image/png"),
    ("gparted", include_bytes!("../web/icons/gparted.svg"), "image/svg+xml"),
    ("handbrake", include_bytes!("../web/icons/handbrake.png"), "image/png"),
    ("heroic", include_bytes!("../web/icons/heroic.png"), "image/png"),
    ("inkscape", include_bytes!("../web/icons/inkscape.png"), "image/png"),
    ("joplin", include_bytes!("../web/icons/joplin.png"), "image/png"),
    ("kdenlive", include_bytes!("../web/icons/kdenlive.png"), "image/png"),
    ("keepassxc", include_bytes!("../web/icons/keepassxc.png"), "image/png"),
    ("kodi", include_bytes!("../web/icons/kodi.png"), "image/png"),
    ("krita", include_bytes!("../web/icons/krita.png"), "image/png"),
    ("libreoffice", include_bytes!("../web/icons/libreoffice.png"), "image/png"),
    ("lutris", include_bytes!("../web/icons/lutris.png"), "image/png"),
    ("missioncenter", include_bytes!("../web/icons/missioncenter.png"), "image/png"),
    ("mpv", include_bytes!("../web/icons/mpv.png"), "image/png"),
    ("nextcloud", include_bytes!("../web/icons/nextcloud.png"), "image/png"),
    ("nodejs", include_bytes!("../web/icons/nodejs.svg"), "image/svg+xml"),
    ("obs-studio", include_bytes!("../web/icons/obs-studio.png"), "image/png"),
    ("obsidian", include_bytes!("../web/icons/obsidian.png"), "image/png"),
    ("okular", include_bytes!("../web/icons/okular.png"), "image/png"),
    ("onlyoffice", include_bytes!("../web/icons/onlyoffice.png"), "image/png"),
    ("podman", include_bytes!("../web/icons/podman.png"), "image/png"),
    ("python3", include_bytes!("../web/icons/python3.svg"), "image/svg+xml"),
    ("qbittorrent", include_bytes!("../web/icons/qbittorrent.png"), "image/png"),
    ("remmina", include_bytes!("../web/icons/remmina.png"), "image/png"),
    ("scribus", include_bytes!("../web/icons/scribus.png"), "image/png"),
    ("shotcut", include_bytes!("../web/icons/shotcut.png"), "image/png"),
    ("signal", include_bytes!("../web/icons/signal.png"), "image/png"),
    ("slack", include_bytes!("../web/icons/slack.png"), "image/png"),
    ("spotify", include_bytes!("../web/icons/spotify.png"), "image/png"),
    ("steam", include_bytes!("../web/icons/steam.png"), "image/png"),
    ("syncthing", include_bytes!("../web/icons/syncthing.svg"), "image/svg+xml"),
    ("telegram", include_bytes!("../web/icons/telegram.png"), "image/png"),
    ("thunderbird", include_bytes!("../web/icons/thunderbird.png"), "image/png"),
    ("timeshift", include_bytes!("../web/icons/timeshift.png"), "image/png"),
    ("virtualbox", include_bytes!("../web/icons/virtualbox.svg"), "image/svg+xml"),
    ("vlc", include_bytes!("../web/icons/vlc.png"), "image/png"),
    ("wireshark", include_bytes!("../web/icons/wireshark.png"), "image/png"),
    ("zoom", include_bytes!("../web/icons/zoom.png"), "image/png"),
];

/// The artwork LuminaHub ships for a catalogue id.
pub fn lookup(id: &str) -> Option<(&'static [u8], &'static str)> {
    BUILTIN_ICONS
        .binary_search_by(|(key, _, _)| (*key).cmp(id))
        .ok()
        .map(|index| (BUILTIN_ICONS[index].1, BUILTIN_ICONS[index].2))
}
