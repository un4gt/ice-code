"""Mirror a verified GitHub nightly to CNB without pushing source or Git commits."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
from urllib.error import HTTPError
from urllib.parse import urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

from release import NIGHTLY_VERSION

API = "https://api.cnb.cool"
FEEDS = ("releases.win.json", "releases.linux.json")


class NoRedirect(HTTPRedirectHandler):
    # Neither the bearer token nor the presigned upload may follow redirects.
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Cnb:
    def __init__(self, repository, token):
        if not token or not re.fullmatch(r"[\w-]+/[\w-]+", repository):
            raise ValueError("Missing token or invalid CNB release repository")
        self.base = f"{API}/{repository}/-/releases"
        self.token = token
        self.http = build_opener(NoRedirect)

    def api(self, method, url, form=None, *, expect_json=True):
        if not url.startswith(self.base + "/") and url != self.base:
            raise ValueError("Unexpected CNB API URL")
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Accept": "application/vnd.cnb.api+json",
        }
        body = None
        if form is not None:
            headers["Content-Type"] = "application/json"
            body = json.dumps(form).encode()
        request = Request(url, data=body, headers=headers, method=method)
        with self.http.open(request, timeout=60) as response:
            data = response.read()
            return json.loads(data) if expect_json else None

    def upload(self, release_url, path):
        size = path.stat().st_size
        print(f"Uploading {path.name} ({size} bytes)", flush=True)
        ticket = self.api(
            "POST",
            f"{release_url}/asset-upload-url",
            {
                "asset_name": path.name,
                "size": size,
                "overwrite": True,
                "ttl": 0,
            },
        )
        upload_url = ticket["upload_url"]
        verify_url = urljoin(API, ticket["verify_url"])
        if urlsplit(upload_url).scheme != "https" or not verify_url.startswith(
            f"{release_url}/asset-upload-confirmation/"
        ):
            raise ValueError("Unexpected CNB upload or verification URL")
        with path.open("rb") as data:
            request = Request(
                upload_url,
                data=data,
                method="PUT",
                headers={
                    "Content-Length": str(size),
                    "Content-Type": "application/octet-stream",
                },
            )
            with self.http.open(request, timeout=600) as response:
                response.read()
        separator = "&" if "?" in verify_url else "?"
        self.api("POST", f"{verify_url}{separator}ttl=0", expect_json=False)

    def publish(self, tag, name, body, paths):
        fields = {"name": name, "body": body, "prerelease": True, "make_latest": "false"}
        try:
            release = self.api("GET", f"{self.base}/tags/{tag}")
        except HTTPError as error:
            if error.code != 404:
                raise
            # CNB tags point to the mirror's own main, not to a GitHub-only SHA.
            release = self.api(
                "POST",
                self.base,
                {
                    **fields,
                    "tag_name": tag,
                    "target_commitish": "main",
                    "draft": True,
                },
            )
        release_url = f"{self.base}/{release['id']}"
        for path in paths:
            self.upload(release_url, path)
        result = self.api("GET", release_url)
        sizes = {asset["name"]: asset["size"] for asset in result["assets"]}
        for path in paths:
            if sizes.get(path.name) != path.stat().st_size:
                raise ValueError(f"Missing or incomplete CNB asset: {path.name}")
        self.api("PATCH", release_url, {**fields, "draft": False}, expect_json=False)
        print(f"Published CNB release {tag}")


def mirror(cnb, directory, metadata, tag, latest):
    if (
        metadata["isDraft"]
        or not metadata["isPrerelease"]
        or metadata["tagName"] != tag
        or not re.fullmatch("v" + NIGHTLY_VERSION, tag)
    ):
        raise ValueError("Expected the published GitHub nightly for this run")
    paths = sorted(path for path in directory.iterdir() if path.is_file())
    feeds = [directory / name for name in FEEDS]
    for feed in feeds:
        assets = json.loads(feed.read_text(encoding="utf8"))["Assets"]
        if len(assets) != 1 or assets[0]["Version"] != tag[1:]:
            raise ValueError(f"Unexpected version in {feed.name}")
        asset = assets[0]
        package = directory / asset["FileName"]
        if package not in paths or package.stat().st_size != asset["Size"]:
            raise ValueError(f"Missing package for {feed.name}")
        with package.open("rb") as handle:
            digest = hashlib.file_digest(handle, "sha256").hexdigest()
        if digest != asset["SHA256"].lower():
            raise ValueError(f"Package checksum mismatch in {feed.name}")

    cnb.publish(tag, metadata["name"], metadata["body"] or "", paths)
    # CNB's list API needs a token. Publish only the two small public indexes at
    # a fixed tag, after the versioned packages are complete and visible.
    if latest == tag:
        cnb.publish("ice-nightly", "Ice Code Nightly · Update feeds", metadata["url"], feeds)
    else:
        print("Skipping feed update for an older nightly.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("release", type=Path)
    parser.add_argument("metadata", type=Path)
    args = parser.parse_args()
    client = Cnb(os.environ["ICE_CNB_REPOSITORY"], os.environ["CNB_RELEASE_TOKEN"])
    mirror(
        client,
        args.release,
        json.loads(args.metadata.read_text(encoding="utf8")),
        os.environ["TAG"],
        os.environ["LATEST_NIGHTLY"],
    )
