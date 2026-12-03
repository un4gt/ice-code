"""Run the shipped CLI and Server without a source checkout or external web assets."""
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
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
    output = subprocess.check_output([exe, "--version"], text=True, cwd=directory)
    if output.split()[-1] != version:
        raise ValueError(f"Unexpected binary version: {output}")
    with (directory / "stdout.log").open("wb") as log:
        env = {**os.environ, "HOME": str(directory), "USERPROFILE": str(directory)}
        proc = subprocess.Popen([exe, *args, "--port", "0", "--base-dir", directory / "data"],
                                cwd=directory, env=env, stdout=log)
        try:
            deadline = time.monotonic() + 45
            while True:
                match = re.search(rb"ice code listening on (http://127\.0\.0\.1:\d+)",
                                  (directory / "stdout.log").read_bytes())
                if match:
                    break
                if proc.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError(f"{exe.name} did not start")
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
            with urlopen(Request(origin + "/pair", headers={"Accept": "text/html"}), timeout=10) as response:
                if response.read() != html:
                    raise ValueError("SPA navigation failed")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def verify(artifacts, target, version):
    for package, binary, args in (("ice-code-cli", "ice", ["serve"]), ("ice-code-server", "ice-server", [])):
        with tempfile.TemporaryDirectory() as work:
            directory = Path(work)
            if "windows" in target:
                exe = directory / (binary + ".exe")
                with zipfile.ZipFile(artifacts / f"{package}-{target}.zip") as archive:
                    exe.write_bytes(archive.read(exe.name))
            else:
                exe = directory / binary
                with tarfile.open(artifacts / f"{package}-{target}.tar.xz") as archive:
                    member, = (m for m in archive if m.isfile() and Path(m.name).name == binary)
                    with archive.extractfile(member) as stream:
                        exe.write_bytes(stream.read())
                exe.chmod(0o755)
            smoke(exe, args, directory, version)


if __name__ == "__main__":
    verify(Path(sys.argv[1]), *sys.argv[2:])
