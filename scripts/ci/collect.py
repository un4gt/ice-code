"""Collect cargo-dist CLI/Server files and generate release-wide SHA256SUMS."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil


def collect_dist(manifest, artifacts, output):
    plan = json.loads(manifest.read_text(encoding="utf8"))
    artifacts_by_name = {item["name"]: item for item in plan["artifacts"].values()}
    output.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(manifest, output / "dist-manifest.json")
    for name in sorted(artifacts_by_name):
        if Path(name).name != name or not (artifacts / name).stat().st_size:
            raise ValueError(f"Invalid or empty release artifact: {name}")
        shutil.copyfile(artifacts / name, output / name)


def write_checksums(release_dir):
    manifest_path = release_dir / "dist-manifest.json"
    artifacts_by_name = {}
    if manifest_path.is_file():
        plan = json.loads(manifest_path.read_text(encoding="utf8"))
        artifacts_by_name = {item["name"]: item for item in plan["artifacts"].values()}

    files = sorted(
        path.name
        for path in release_dir.iterdir()
        if path.is_file() and path.name != "SHA256SUMS"
    )
    if not files:
        raise ValueError(f"No release files found in {release_dir}")

    with (release_dir / "SHA256SUMS").open("w", encoding="utf8", newline="\n") as checksums:
        for name in files:
            asset_path = release_dir / name
            if asset_path.stat().st_size == 0:
                raise ValueError(f"Empty release artifact: {name}")
            with asset_path.open("rb") as asset:
                digest = hashlib.file_digest(asset, "sha256").hexdigest()
            entry = artifacts_by_name.get(name, {})
            if entry.get("checksum") and entry.get("checksums", {}).get("sha256") != digest:
                raise ValueError(f"Release manifest checksum does not match {name}")
            print(f"{digest}  {name}", file=checksums)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="mode", required=True)
    dist_cmd = sub.add_parser("dist")
    dist_cmd.add_argument("manifest", type=Path)
    dist_cmd.add_argument("artifacts", type=Path)
    dist_cmd.add_argument("output", type=Path)
    sum_cmd = sub.add_parser("checksums")
    sum_cmd.add_argument("release_dir", type=Path)
    args = parser.parse_args()
    if args.mode == "dist":
        collect_dist(args.manifest, args.artifacts, args.output)
    else:
        write_checksums(args.release_dir)
