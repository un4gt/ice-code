"""Run end-to-end HTTP smoke checks for ICE Code CLI and standalone Server binaries."""
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import time
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urljoin
from urllib.request import Request, urlopen


class Scripts(HTMLParser):
    def __init__(self):
        super().__init__()
        self.sources = []

    def handle_starttag(self, tag, attrs):
        src = dict(attrs).get("src")
        if tag == "script" and src:
            self.sources.append(src)


def smoke(exe, args, directory, version):
    directory.mkdir(parents=True, exist_ok=True)
    output = subprocess.check_output([exe, "--version"], text=True, cwd=directory)
    if output.split()[-1] != version:
        raise ValueError(f"Unexpected binary version: {output}")
    log_path = directory / "stdout.log"
    with log_path.open("wb") as log:
        env = {**os.environ, "HOME": str(directory), "USERPROFILE": str(directory)}
        env.pop("ICE_WEB_DIST", None)
        proc = subprocess.Popen(
            [exe, *args, "--port", "0", "--base-dir", directory / "data"],
            cwd=directory,
            env=env,
            stdout=log,
        )
        try:
            deadline = time.monotonic() + 45
            while True:
                match = re.search(
                    rb"(?i:ICE Code) listening on (http://127\.0\.0\.1:\d+)",
                    log_path.read_bytes(),
                )
                if match:
                    break
                if proc.poll() is not None or time.monotonic() >= deadline:
                    tail = log_path.read_text(encoding="utf8", errors="replace").strip()
                    raise RuntimeError(f"{exe.name} did not start (stdout={tail!r})")
                time.sleep(0.1)
            origin = match[1].decode()
            with urlopen(origin, timeout=10) as response:
                html = response.read()
            scripts = Scripts()
            scripts.feed(html.decode("utf8"))
            if not scripts.sources:
                raise ValueError("No script in the bundled web index")
            with urlopen(urljoin(origin, scripts.sources[0]), timeout=10) as response:
                if not response.read(1) or "javascript" not in response.headers["Content-Type"]:
                    raise ValueError("Missing bundled JavaScript")
            with urlopen(
                Request(origin + "/pair", headers={"Accept": "text/html"}), timeout=10
            ) as response:
                if response.read() != html:
                    raise ValueError("SPA navigation failed")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def verify_server_archive(archive_path: Path, version: str):
    if not archive_path.is_file() or archive_path.stat().st_size == 0:
        raise FileNotFoundError(f"Missing or empty server archive: {archive_path}")
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work)
        exe = directory / "ice-server"
        with tarfile.open(archive_path, "r:*") as archive:
            members = [m for m in archive if m.isfile()]
            names = {Path(m.name).name for m in members}
            if "LICENSE.t3code" not in names:
                raise ValueError(f"Server archive is missing LICENSE.t3code: {archive_path.name}")
            server_members = [m for m in members if Path(m.name).name == "ice-server"]
            if len(server_members) != 1:
                raise ValueError(
                    f"Expected one ice-server binary in {archive_path.name}, found {len(server_members)}"
                )
            with archive.extractfile(server_members[0]) as stream:
                exe.write_bytes(stream.read())
        exe.chmod(0o755)
        smoke(exe, [], directory, version)
    print(f"Verified standalone server archive {archive_path.name} for {version}.")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(f"Usage: {sys.argv[0]} <server-archive.tar.gz> <version>")
    verify_server_archive(Path(sys.argv[1]), sys.argv[2])
