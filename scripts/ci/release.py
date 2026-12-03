"""Derive release metadata and stamp manifests in a disposable GitHub Actions checkout."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
from datetime import datetime, timezone

BASE = Path(__file__).resolve().parents[2]
STABLE = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
VERSION = STABLE + r"(?:-nightly\.[0-9]{8}\.[1-9][0-9]*\.[1-9][0-9]*)?"


def release_version():
    if os.environ.get("GITHUB_EVENT_NAME") == "push" and os.environ["GITHUB_REF_TYPE"] == "tag":
        tag = os.environ["GITHUB_REF_NAME"]
        if re.fullmatch("v" + STABLE, tag):
            return tag[1:]
        if tag != nightly_tag():
            raise ValueError("Nightly tag must match the first 12 characters of its commit SHA")
    manifest = tomllib.loads((BASE / "Cargo.toml").read_text(encoding="utf8"))
    base = manifest["workspace"]["package"]["version"]
    date = datetime.now(timezone.utc).strftime("%Y%m%d")
    return f"{base}-nightly.{date}.{os.environ['GITHUB_RUN_NUMBER']}.{os.environ['GITHUB_RUN_ATTEMPT']}"


def nightly_tag():
    sha = os.environ["GITHUB_SHA"]
    if not re.fullmatch("[0-9a-f]{40}", sha):
        raise ValueError("Invalid commit SHA")
    return f"nightly-{sha[:12]}"


def release_source():
    repo = os.environ["GITHUB_REPOSITORY"]

    def api(path):
        return json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/{path}"]))

    run_id = os.environ.get("NATIVE_RUN")
    if run_id:
        if not run_id.isdecimal():
            raise ValueError("Invalid source run")
        run = api(f"actions/runs/{run_id}")
        sha = run["head_sha"]
        tag = f"nightly-{sha[:12]}"
        if (run["path"] != ".github/workflows/release.yml" or run["event"] not in
                {"push", "workflow_dispatch", "schedule"} or run["head_repository"]["full_name"] != repo
                or api(f"git/ref/tags/{tag}")["object"]["sha"] != sha):
            raise ValueError("Expected a Release workflow for the tagged commit in this repository")
        jobs = api(f"actions/runs/{run_id}/jobs?per_page=100")["jobs"]
        passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
        for os_name, target in [("ubuntu-24.04", "x86_64-unknown-linux-gnu"),
                                ("windows-2022", "x86_64-pc-windows-msvc")]:
            if {f"test / test ({os_name})", f"native ({os_name}, {target})"} - passed:
                raise ValueError("Source run did not pass both native builds and test suites")
        version = os.environ["NATIVE_VERSION"]
        if "-nightly." not in version:
            raise ValueError("Only nightly artifacts can be resumed")
        return version, tag, sha, ""
    version = release_version()
    sha = os.environ["GITHUB_SHA"]
    runs = api(f"actions/workflows/ci.yml/runs?event=push&head_sha={sha}&per_page=1")["workflow_runs"]
    ci_run = runs[0]["id"] if runs and runs[0]["conclusion"] in {None, "success"} else ""
    return version, nightly_tag() if "-nightly." in version else f"v{version}", sha, ci_run


def prepare(version, repository):
    if not re.fullmatch(VERSION, version) or not re.fullmatch(r"[\w.-]+/[\w.-]+", repository):
        raise ValueError("Invalid release version or GitHub repository")
    root = BASE / "Cargo.toml"
    original = root.read_text(encoding="utf8")
    workspace = tomllib.loads(original)["workspace"]
    source_version = workspace["package"]["version"]
    # Replace just the workspace version and local package versions in Cargo.lock.
    updated, count = re.subn(r'(\[workspace\.package\]\s+version = ")[^"]+(")',
                             lambda m: m[1] + version + m[2], original)
    if count != 1:
        raise ValueError("Expected one workspace package version")
    root.write_text(updated, encoding="utf8")
    lock = BASE / "Cargo.lock"
    contents = lock.read_text(encoding="utf8")
    for member in workspace["members"]:
        manifest = BASE / member / "Cargo.toml"
        source = manifest.read_text(encoding="utf8")
        name = tomllib.loads(source)["package"]["name"]
        url = f'repository = "https://github.com/{repository}"'
        if "repository" in tomllib.loads(source)["package"]:
            source, replaced = re.subn(r"(?m)^repository = .*?$", url, source, count=1)
            if replaced != 1:
                raise ValueError(f"Unsupported repository declaration for {name}")
        else:
            source = source.replace("[package]\n", f"[package]\n{url}\n", 1)
        manifest.write_text(source, encoding="utf8")
        prefix = f'[[package]]\nname = "{name}"\nversion = "'
        old = f'{prefix}{source_version}"'
        if contents.count(old) != 1:
            raise ValueError(f"Missing unique lockfile entry for {name}")
        contents = contents.replace(old, f'{prefix}{version}"')
    lock.write_text(contents, encoding="utf8")
    desktop = BASE / "packaging/desktop/dist.toml"
    source = desktop.read_text(encoding="utf8")
    updated, count = re.subn(r'(?m)^version = "[^"]+"$', f'version = "{version}"', source)
    if count != 1:
        raise ValueError("Expected one Desktop distribution version")
    desktop.write_text(updated.replace(tomllib.loads(source)["package"]["repository"],
                                       f"https://github.com/{repository}"), encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--prepare", metavar="VERSION")
    parser.add_argument("--set-download-tag", metavar="MANIFEST", type=Path)
    args = parser.parse_args()
    if args.prepare:
        prepare(args.prepare, os.environ["GITHUB_REPOSITORY"])
    elif args.set_download_tag:
        # dist selects packages by SemVer. Its global installer build reuses the
        # hosting URLs from these native manifests, including the actual Git tag.
        manifest = json.loads(args.set_download_tag.read_text(encoding="utf8"))
        tag = os.environ["TAG"]
        for release in manifest["releases"]:
            github = release["hosting"]["github"]
            base, _ = github["artifact_download_path"].rsplit("/", 1)
            github["artifact_download_path"] = f"{base}/{tag}"
        args.set_download_tag.write_text(json.dumps(manifest), encoding="utf8")
    else:
        version, tag, sha, ci_run = release_source()
        if not re.fullmatch(VERSION, version):
            raise ValueError("Invalid release version")
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf8") as out:
            print(f"version={version}", f"tag={tag}", f"sha={sha}", f"ci_run={ci_run}",
                  f"channel={'nightly' if '-nightly.' in version else 'stable'}", sep="\n", file=out)
