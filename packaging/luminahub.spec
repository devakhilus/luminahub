Name:           luminahub
Version:        0.8.1
Release:        1%{?dist}
Summary:        Lumina Hub by Akhil Uthaman - app store for every Linux distribution
License:        MIT
BuildArch:      x86_64
URL:            https://t.me/LinuxLuminaries
Vendor:         Akhil Uthaman
Recommends:     polkit
Recommends:     flatpak
Recommends:     python3-gi
Recommends:     webkit2gtk4.1

%description
Lumina Hub by Akhil Uthaman - a fast, Play-Store-style software centre with no account
and no daemon.

It installs and removes applications through the distribution's own package
manager (dnf, zypper, apt, pacman, apk) or Flatpak, detects what is already
installed, and opens as a clean app window. It also searches the configured
repositories directly (with a dependency preview), and manages those
repositories - add, enable, disable and remove - from its Settings panel.
The entire interface is embedded in one static binary, so it starts
instantly and needs no particular C library version.

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}/usr/bin \
         %{buildroot}/usr/lib/luminahub \
         %{buildroot}/usr/share/applications \
         %{buildroot}/usr/share/icons/hicolor/scalable/apps
install -m 0755 /tmp/luminahub-debroot/usr/lib/luminahub/luminahub %{buildroot}/usr/lib/luminahub/luminahub
install -m 0755 /tmp/luminahub-debroot/usr/lib/luminahub/luminahub-window %{buildroot}/usr/lib/luminahub/luminahub-window
install -m 0755 /tmp/luminahub-debroot/usr/bin/luminahub-gui %{buildroot}/usr/bin/luminahub-gui
install -m 0644 /tmp/luminahub-debroot/usr/share/applications/LuminaHub.desktop %{buildroot}/usr/share/applications/LuminaHub.desktop
install -m 0644 /tmp/luminahub-debroot/usr/share/icons/hicolor/scalable/apps/luminahub.svg %{buildroot}/usr/share/icons/hicolor/scalable/apps/luminahub.svg

%files
%defattr(-,root,root,-)
/usr/bin/luminahub-gui
/usr/lib/luminahub/luminahub
/usr/lib/luminahub/luminahub-window
/usr/share/applications/LuminaHub.desktop
/usr/share/icons/hicolor/scalable/apps/luminahub.svg

%changelog
* Tue Dec 08 2026 Akhil Uthaman <akhil@localhost> - 0.8.1-1
- Craft apps: the install log now sits at the top of the menu instead of under the cards, and
  a failed install reports the actual error line rather than pointing at a log you cannot find.
- Craft apps: on dnf systems the install now skips the signature check on its own local
  package (the SHA-256 from the signed catalogue is still verified first) and falls back to
  rpm, so RHEL 10 and Fedora's dnf5 installs the suite instead of stopping.

* Tue Dec 08 2026 Akhil Uthaman <akhil@localhost> - 0.8.0-1
- Craft apps: a new menu that lists the Craft App Suite from the same signed catalogue
  the Craft launcher reads, installs the build for this distribution and processor from
  the app's own release after checking its SHA-256, and offers Update when a newer
  release is out.

* Mon Dec 07 2026 Akhil Uthaman <akhil@localhost> - 0.7.1-1
- Updates: the refresh button now asks dnf for fresh repository metadata, so a new
  release shows up right away instead of after dnf's 48-hour cache, and without
  running `sudo dnf clean all` first.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.7.0-1
- The detail window now shows real screenshots of every app, two per app, shipped
  inside the binary so they work with no network at all.
- Every card says how much space the app takes on disk, and installed apps are
  marked on the card itself.
- New Discover screenshot in the README.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.5-1
- The top bar has a black and white switch: the window can now be dark (black) or light
  (white), and the choice is remembered the next time the window opens.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.4-1
- The window title, the menu entry and the close prompt now read "Lumina Hub".
- Settings has a theme colour switcher (blue, orange, green or violet), remembered
  the next time the window opens.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.3-1
- Closing the window now asks first ("Close LuminaHub?"), so an install or update that is
  still running is not cut off by accident.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.2-1
- Every entry now shows its real logo, shipped inside LuminaHub itself, so the artwork is there
  for apps that are not installed yet and on desktops with any (or no) icon theme.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.1-1
- Real app icons: each app shows its own artwork from the desktop icon theme, Flatpak
  exports or pixmaps, and falls back to the letter tile when nothing is installed.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.6.0-1
- No glibc requirement: built as one static musl binary.
- Password prompts without a terminal: sudo askpass dialog (zenity, kdialog, qarma, yad,
  ssh-askpass) when there is no polkit agent, terminal only as the last resort.
- Instant repository search from an in-memory package index read once in the background.
- Window: GTK 4 + WebKit 6.0 joins GTK 3 + WebKit2 4.1/4.0.
- Repositories: edit one section of a shared .repo file, main apt sources.list entries, and
  pacman.conf (add, enable, disable, remove) with .luminahub.bak backups.

* Sun Dec 06 2026 Akhil Uthaman <akhil@localhost> - 0.5.0-1
- Rebrand AppHub to LuminaHub: new name, package, binary, config and desktop entries.
- Rebuilt for Red Hat, Debian/Ubuntu and as a portable AppImage.

* Sun Dec 06 2026 LuminaHub <luminahub@localhost> - 0.4.0-1
- Updates: a new Updates view lists every pending package and Flatpak update, with one-click
  update per item or everything at once, a live log, and an Update button on installed apps.
- Bump to 0.4.0.

* Sun Dec 06 2026 LuminaHub <luminahub@localhost> - 0.3.1-1
- Fix repository search: drop the --available flag that broke dnf search, tolerate looser output, surface command errors, and stop caching failed searches.
- Search the distribution's repositories, not just the built-in catalog.
- Install any repository package with its dependencies, with a dependency list.
- Settings: add, enable, disable and remove repositories, pick the install source.
- Choose which enabled repository a package install comes from.
- Developer credit and Telegram channel in the sidebar.

* Sun Dec 06 2026 LuminaHub <luminahub@localhost> - 0.2.0-1
- Choose the source per app: distribution repository or Flatpak.
- Own GTK/WebKit window instead of a browser tab.
- One-click Flatpak setup, and a terminal fallback when no polkit agent exists.

* Sun Dec 06 2026 LuminaHub <luminahub@localhost> - 0.1.0-1
- First release: discover, search, install and remove apps on any distribution.
