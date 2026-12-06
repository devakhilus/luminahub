#!/usr/bin/env python3
"""Build the small apt repository that GitHub Pages serves for LuminaHub.

    ./packaging/make-apt-repo.py --debs incoming --out public
    sudo apt install ./luminahub_0.6.3_amd64.deb   # from anywhere else

The layout is a "flat" archive: `Packages`, `Packages.gz` and `Release` sit at
the root next to the `.deb` files, which is what `deb [trusted=yes] <url> ./`
expects. Every `.deb` already in `--out` is kept, so old versions stay
downloadable when a new release is added.

Nothing here needs root or any apt helper: `dpkg-deb` reads the control fields
and the checksums are computed directly.
"""

import argparse
import gzip
import hashlib
import html
import os
import shutil
import subprocess
import sys
from datetime import datetime, timezone

# Fields copied from the package's own control file, in the order apt likes.
CONTROL_FIELDS = [
    "Package",
    "Version",
    "Architecture",
    "Section",
    "Priority",
    "Maintainer",
    "Installed-Size",
    "Depends",
    "Recommends",
    "Suggests",
    "Homepage",
]


def control_fields(path):
    """Every field of a .deb, including the full Description block."""
    try:
        text = subprocess.run(
            ["dpkg-deb", "-f", path],
            capture_output=True,
            check=True,
            text=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        print("cannot read %s: %s" % (path, error), file=sys.stderr)
        return None

    fields = {}
    current = None
    for line in text.splitlines():
        if line.startswith(" ") or line.startswith("\t"):
            if current:  # a continuation of the previous field
                fields[current] += "\n" + line
            continue
        if ":" not in line:
            continue
        name, value = line.split(":", 1)
        current = name.strip()
        fields[current] = value.strip()
    return fields


def digest(path, algorithm):
    hasher = hashlib.new(algorithm)
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            hasher.update(block)
    return hasher.hexdigest()


def stanza(path, filename):
    fields = control_fields(path)
    if not fields or "Package" not in fields or "Version" not in fields:
        return None
    lines = []
    for name in CONTROL_FIELDS:
        if fields.get(name):
            lines.append("%s: %s" % (name, fields[name]))
    lines.append("Filename: ./" + filename)
    lines.append("Size: %d" % os.path.getsize(path))
    lines.append("SHA256: " + digest(path, "sha256"))
    description = fields.get("Description")
    if description:
        # The continuation lines already carry their leading space.
        lines.extend(("Description: " + description).split("\n"))
    return "\n".join(lines)


def release_file(packages, packages_gz, base_url):
    lines = [
        "Origin: LuminaHub",
        "Label: LuminaHub",
        "Suite: stable",
        "Codename: stable",
        "Date: " + datetime.now(timezone.utc).strftime("%a, %d %b %Y %H:%M:%S UTC"),
        "Architectures: amd64",
        "Description: LuminaHub by Akhil Uthaman - app store for every Linux distribution",
        "Base-URL: " + base_url,
    ]
    for label, algorithm in (("MD5Sum", "md5"), ("SHA256", "sha256")):
        lines.append(label + ":")
        for name in ("Packages", "Packages.gz"):
            path = packages if name == "Packages" else packages_gz
            lines.append(
                " %s %16d %s"
                % (digest(path, algorithm), os.path.getsize(path), name)
            )
    return "\n".join(lines) + "\n"


def index_page(entries, base_url):
    rows = "\n".join(
        '        <tr><td>%s</td><td>%s</td><td>%s</td><td><a href="./%s">%s</a></td></tr>'
        % (html.escape(name), html.escape(version), html.escape(arch), html.escape(filename),
           html.escape(filename))
        for name, version, arch, filename in entries
    )
    return """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>LuminaHub apt repository</title>
<style>
 body { margin: 0; padding: 40px 24px; background: #0a0c11; color: #e7ecf5;
        font: 16px/1.6 -apple-system, "Segoe UI", Roboto, Ubuntu, sans-serif; }
 main { max-width: 780px; margin: 0 auto; }
 h1 { font-size: 26px; margin: 0 0 6px; }
 p.lead { color: #9aa6bb; margin: 0 0 26px; }
 code, pre { font-family: "JetBrains Mono", ui-monospace, monospace; font-size: 13.5px; }
 pre { background: #11151d; border: 1px solid #222a38; border-radius: 10px;
       padding: 16px 18px; overflow-x: auto; }
 a { color: #7aa2ff; }
 table { width: 100%%; border-collapse: collapse; margin-top: 14px; }
 th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #1d2532; font-size: 14px; }
 th { color: #9aa6bb; font-weight: 600; }
</style>
</head>
<body>
<main>
  <h1>LuminaHub apt repository</h1>
  <p class="lead">Signed-free, small flat archive served by GitHub Pages. Add it once, then
  install and update LuminaHub like any other package.</p>

  <pre>echo "deb [trusted=yes] %(base)s ./" | sudo tee /etc/apt/sources.list.d/luminahub.list
sudo apt update
sudo apt install luminahub</pre>

  <p class="lead">Remove it again with
  <code>sudo rm /etc/apt/sources.list.d/luminahub.list</code>.</p>

  <table>
    <thead><tr><th>Package</th><th>Version</th><th>Arch</th><th>File</th></tr></thead>
    <tbody>
%(rows)s
    </tbody>
  </table>
</main>
</body>
</html>
""" % {"base": html.escape(base_url), "rows": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debs", action="append", default=[],
                        help="directory holding new .deb files (may be repeated)")
    parser.add_argument("--out", required=True, help="repository directory to write")
    parser.add_argument("--base-url", required=True,
                        help="public URL of the repository, for the instructions page")
    args = parser.parse_args()

    os.makedirs(args.out, exist_ok=True)

    # New packages first, then whatever the repository already had.
    candidates = []
    for directory in args.debs + [args.out]:
        if os.path.isdir(directory):
            for name in sorted(os.listdir(directory)):
                if name.endswith(".deb"):
                    candidates.append(os.path.join(directory, name))

    seen = {}
    entries = []
    for path in candidates:
        filename = os.path.basename(path)
        fields = control_fields(path) or {}
        key = (fields.get("Package"), fields.get("Version"), fields.get("Architecture"))
        if None in key:
            print("skipping %s: not a package" % filename, file=sys.stderr)
            continue
        if key in seen:
            continue
        seen[key] = path
        target = os.path.join(args.out, filename)
        if os.path.abspath(path) != os.path.abspath(target):
            shutil.copy2(path, target)
        entries.append((key[0], key[1], key[2], filename))

    entries.sort()
    stanzas = []
    for _name, _version, _arch, filename in entries:
        text = stanza(os.path.join(args.out, filename), filename)
        if text:
            stanzas.append(text)

    packages_path = os.path.join(args.out, "Packages")
    with open(packages_path, "w", encoding="utf-8") as handle:
        handle.write("\n\n".join(stanzas) + "\n")

    packages_gz = os.path.join(args.out, "Packages.gz")
    with open(packages_path, "rb") as source, gzip.GzipFile(
        filename="", mode="wb", fileobj=open(packages_gz, "wb"), mtime=0
    ) as target:
        shutil.copyfileobj(source, target)

    release_path = os.path.join(args.out, "Release")
    with open(release_path, "w", encoding="utf-8") as handle:
        handle.write(release_file(packages_path, packages_gz, args.base_url))

    with open(os.path.join(args.out, "index.html"), "w", encoding="utf-8") as handle:
        handle.write(index_page(entries, args.base_url))

    # GitHub Pages should serve everything without Jekyll processing it.
    open(os.path.join(args.out, ".nojekyll"), "w").close()

    for name, version, arch, filename in entries:
        print("in repository: %s %s (%s) %s" % (name, version, arch, filename))
    print("wrote Packages, Packages.gz, Release and index.html in %s" % args.out)


if __name__ == "__main__":
    main()
