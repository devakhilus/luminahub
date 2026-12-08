![Lumina Hub — Discover screen](assets/luminahub-discover.png)

# Lumina Hub — an app store for every Linux distribution

**Lumina Hub by Akhil Uthaman.**

Website: [akhilus.thedev.me/luminahub](https://akhilus.thedev.me/luminahub/)

A Play-Store-style software centre that runs on Red Hat / Fedora / Rocky / Alma, Ubuntu / Debian,
openSUSE, Arch / Manjaro and Alpine. One small static binary, no account, no login, no background
service: it opens, shows apps, installs them with your distribution's own package manager
(dnf, zypper, apt, pacman, apk) or Flatpak, and gets out of the way.

## Install

Red Hat / Fedora / Rocky / Alma / openSUSE, from the Lumina Hub repository (recommended — updates
arrive with `sudo dnf upgrade`):

```sh
sudo curl -fsSL -o /etc/yum.repos.d/luminahub.repo \
  https://raw.githubusercontent.com/devakhilus/luminahub/rpm-repo/luminahub.repo
sudo dnf install luminahub
```

The repository is rebuilt from every release automatically and keeps the last few versions.
Remove it again with `sudo rm /etc/yum.repos.d/luminahub.repo`.

Red Hat / Fedora / Rocky / Alma / openSUSE, from a downloaded file:

```sh
sudo dnf install ./luminahub-0.7.0-1.x86_64.rpm      # or: sudo zypper install ./luminahub-0.7.0-1.x86_64.rpm
```

Debian / Ubuntu, as a normal package from the Lumina Hub repository (recommended — updates arrive
with `sudo apt upgrade`):

```sh
echo "deb [trusted=yes] https://github.com/devakhilus/luminahub/releases/latest/download ./" | sudo tee /etc/apt/sources.list.d/luminahub.list
sudo apt update
sudo apt install luminahub
```

The repository is rebuilt from every release automatically, so it always carries the newest
version. Remove it again with `sudo rm /etc/apt/sources.list.d/luminahub.list`.

Debian / Ubuntu, from a downloaded file:

```sh
sudo apt install ./luminahub_0.7.0_amd64.deb
```

Any distribution, no install at all (AppImage):

```sh
chmod +x LuminaHub-0.7.0-x86_64.AppImage
./LuminaHub-0.7.0-x86_64.AppImage
```

Then start **Lumina Hub** from the applications menu (or run `luminahub-gui`). It opens in its own
window, not in a browser.

For that native window Lumina Hub uses GTK + WebKit, which every GNOME desktop already has: GTK 3 with
WebKit2 4.1 or 4.0, or GTK 4 with WebKit 6.0. If none of them is installed, Lumina Hub opens a
Chromium app window, then Firefox, then your default browser.

## Why it feels faster than GNOME Software

- **One static binary, zero daemons.** No packagekit startup, no appstream cache to rebuild, no
  waiting on a background service that reloads metadata.
- **Embedded UI.** The whole interface lives inside the binary — no web server round trips for
  assets, no theme engine to load.
- **One request to paint.** The store is a single JSON response; search and category filtering
  happen in the browser with no latency.
- **Search never waits.** The whole list of available packages is read once, in the background,
  and searched in memory, so typing a package name does not start the package manager again.
- **No login.** Nothing to sign into and nothing phoning home.

## Using it

- **Discover** shows featured apps and the full catalog (59 hand-picked apps across 8 categories).
- **Black or white window.** The two dots in the top bar switch the whole interface between the
  dark and the light look; Settings adds a theme colour (blue, orange, green or violet). Both
  choices are remembered the next time the window opens.
- **Search** filters the catalog instantly and, as you type, also asks your real repositories for
  matching packages (`dnf search`, `apt-cache search`, `pacman -Ss`, …). Press `/` to jump to the
  search box.
- **Install any repository package.** Pick a result to see its version, repository, and the
  dependencies that come with it, then install it — or remove it again. `Install with dependencies`
  runs the package manager's own install, so every dependency is resolved the normal way.
- **Choose which repository.** A package can be pulled from any enabled repository, or from one you
  pick in the package dialog (DNF).
- **Settings** (gear button, top right) lists every configured repository with its address and
  state. Enable or disable it, remove it, or add a new one (name, address, optional signing key —
  and for APT a distribution and components). There you also choose the preferred install source:
  *Repository first*, *Repository only* or *Flatpak*; the choice shows in the top bar and can be
  changed from there at any time.
- **Choose the source.** Every app lists the places it can come from — the distribution's
  repository (`dnf`, `zypper`, `apt`, `pacman`, `apk`) and Flatpak — with the exact package name,
  what is available on your machine, and why one is not. The repository is the default when it has
  the app.
- **Install** asks for your password through the desktop's own polkit dialog (or `sudo`), then
  streams the package manager's output and progress straight into the app. No polkit agent? Lumina Hub
  offers *Install in a terminal*, which opens a terminal window for the password. Every source also
  shows the exact command so you can always copy it.
- **Set up Flatpak** appears when an app is Flathub-only and Flatpak is missing: one click installs
  Flatpak and adds the Flathub remote.
- **Installed** lists what is already on the machine; open any app to remove it again.
- **Updates** checks what your distribution and Flatpak have pending, shows the current and new
  version of every package, and updates one package or everything in a click. A count sits next to
  the menu entry, and installed apps with a pending update show an **Update** button instead of
  *Installed*.
- **Craft apps** lists every app in the Craft App Suite — PhotoCraft, FilmCraft, VectorCraft,
  WordCraft and the rest — from the same signed catalogue the Craft launcher itself reads. Each card
  shows the version on this computer and the latest release; **Install** and **Update** fetch the
  build for your distribution and processor straight from the app's own release, check it against
  the published SHA-256, then hand it to `apt`, `dnf`, `zypper` or `pacman` (or drop an AppImage in
  `~/Applications` where no native build fits). Nothing is installed before the checksum matches.

## How it works

| Piece | Detail |
| --- | --- |
| Catalog | `src/catalog.json` — name, description, category, and package names per package manager plus the Flatpak id |
| Craft apps | `getartcraft.com/launcher-catalog.toml` — the signed suite catalogue, cached in `~/.cache/luminahub/craft` for six hours, with each app's artwork kept beside it |
| Distribution detection | `/etc/os-release` first, then verified against the binaries actually present |
| Installed state | `rpm -qa`, `dpkg-query`, `pacman -Qq`, `apk info`, `flatpak list` (cached for 4 s) |
| Install source | Chosen per app in the UI: the distribution's repository or Flatpak (Flathub, per-user) |
| Repository search | The package manager's own search, parsed and cached for two minutes |
| Updates | `dnf repoquery --upgrades` (or `check-update`), `zypper list-updates`, `apt-get -s upgrade`, `pacman -Qu`, `flatpak remote-ls --updates` (cached for a minute); the refresh button also passes `--refresh` to dnf/zypper so a new release is not hidden behind the package manager's metadata cache |
| Repositories | `/etc/yum.repos.d`, `/etc/zypp/repos.d`, `/etc/apt/sources.list(.d)`, `/etc/pacman.conf`; changes run through the same privilege chain as installs |
| Preference | Saved in `~/.config/luminahub/settings.json` |
| Privilege | `pkexec` → passwordless `sudo` → a terminal window for the password → root when already root |
| Window | Bundled GTK + WebKit window (`packaging/luminahub-window`), else a Chromium app window, else Firefox |

## Running from source

```sh
cargo build --release
./target/release/luminahub serve --open          # or: serve --host 0.0.0.0 --port 7400
```

Options: `--host` (default `127.0.0.1`), `--port` (default `7317`, next free port if busy),
`--open` (launch a window), `--version`.

For a binary that runs on any distribution regardless of its C library, build the static target:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl   # target/x86_64-unknown-linux-musl/release/luminahub
```

## Tests

```sh
cargo test
```

Covers pending-update parsing for every package manager, update command building, progress-percentage parsing, ANSI/carriage-return cleanup, source selection (repository
first, Flatpak still offered, honest reasons when neither works), terminal wrapping, the job
pipeline (streaming output, success and failure states), repository file parsing (dnf/zypper INI,
APT `.list`/deb822, pacman), repository actions, package-search output from every package manager,
dependency-list cleanup, and adding a repository.
