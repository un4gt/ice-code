"""Check the ICE Code Web frontend before packaging and after serving it."""
import argparse
from html.parser import HTMLParser
import json
from pathlib import Path
import re
from xml.etree import ElementTree

BRAND = Path(__file__).resolve().parents[2] / "assets/brand"
WEB_NAME = "ICE Code Web"
FORBIDDEN_WEB_SEGMENTS = {
    "node_modules",
    "@anthropic-ai",
    "claude",
    "claude-agent-sdk",
    "node.exe",
    "claude.exe",
    "sidecar.mjs",
}


class WebIndex(HTMLParser):
    def __init__(self):
        super().__init__()
        self.titles = []
        self.in_title = False
        self.links = {}
        self.splash = {}
        self.entry = None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "title":
            self.in_title = True
            self.titles.append("")
        elif tag == "link":
            self.links[attrs.get("rel")] = attrs.get("href")
        elif tag == "img" and attrs.get("id") == "boot-shell-logo":
            self.splash = attrs
        elif tag == "script" and attrs.get("type") == "module" and attrs.get("src"):
            self.entry = attrs["src"]

    def handle_data(self, data):
        if self.in_title:
            self.titles[-1] += data

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False


def validate_index(html, *, nightly=False):
    page = WebIndex()
    page.feed(html.decode("utf8"))
    page.close()
    if len(page.titles) != 1 or not re.fullmatch(
        rf"{WEB_NAME}( \((Beta|Nightly)\))?", page.titles[0]
    ):
        raise ValueError(f"Expected a production {WEB_NAME} title, got {page.titles!r}")
    if nightly and page.titles[0] != f"{WEB_NAME} (Nightly)":
        raise ValueError(f"Expected the Nightly channel, got {page.titles[0]!r}")
    for rel, href in (
        ("manifest", "/manifest.webmanifest"),
        ("icon", "/favicon.ico"),
        ("apple-touch-icon", "/apple-touch-icon.png"),
    ):
        if page.links.get(rel) != href:
            raise ValueError(f"Expected {rel} link to {href} in the Web index")
    if page.splash.get("alt") != WEB_NAME or page.splash.get("src") != "/apple-touch-icon.png":
        raise ValueError(f"Wrong {WEB_NAME} splash screen")
    if not re.fullmatch(r"/assets/[\w.-]+\.js", page.entry or ""):
        raise ValueError(f"Invalid Web entry script: {page.entry!r}")
    return page.entry


def validate_brand_assets(read):
    manifest = json.loads(read("manifest.webmanifest"))
    if manifest.get("name") != WEB_NAME or manifest.get("short_name") != WEB_NAME:
        raise ValueError(f"Expected {WEB_NAME} in the installable Web app manifest")
    icons = {icon["src"] for icon in manifest["icons"]}
    if not {"/icon-192x192.png", "/icon-512x512.png"} <= icons:
        raise ValueError("Missing installable Web app icons")
    public = BRAND / "public"
    for src in icons | {"/favicon.ico", "/apple-touch-icon.png"}:
        if not re.fullmatch(r"/[\w-]+\.(png|ico|svg)", src):
            raise ValueError(f"Unexpected Web icon path: {src!r}")
        name = src[1:]
        expected = (public / name).read_bytes()
        actual = read(name)
        if name.endswith(".svg"):
            # Linux builds are also verified on Windows with a CRLF checkout.
            expected = expected.replace(b"\r\n", b"\n")
            actual = actual.replace(b"\r\n", b"\n")
        if expected != actual:
            raise ValueError(f"Web icon does not match ICE Code: {name}")


def validate_web_dist(source, *, nightly=False):
    entry = validate_index((source / "index.html").read_bytes(), nightly=nightly)
    script = source / entry[1:]
    if not script.is_file() or not script.stat().st_size:
        raise ValueError(f"Missing Web entry script: {entry}")
    validate_brand_assets(lambda name: (source / name).read_bytes())

    # The sidebar draws an inline SVG. Updating only the public icons and
    # index.html must not let an old application bundle through.
    mark = ElementTree.parse(BRAND / "ice-code-mark.svg")
    missing = {path.attrib["d"].encode() for path in mark.findall(".//{*}path")}
    missing.add(WEB_NAME.encode())
    for path in source.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(source)
        if any(part.lower() in FORBIDDEN_WEB_SEGMENTS for part in relative.parts):
            raise ValueError(f"Unexpected runtime dependency in web-dist: {relative.as_posix()}")
        if missing and relative.parts[0] == "assets" and path.suffix == ".js":
            data = path.read_bytes()
            missing = {item for item in missing if item not in data}
    if missing:
        raise ValueError(f"Missing {WEB_NAME} name or sidebar mark in compiled JavaScript")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--nightly", action="store_true", help="Require the Nightly title")
    args = parser.parse_args()
    validate_web_dist(args.directory, nightly=args.nightly)
    print(f"Verified {WEB_NAME} in {args.directory}")
