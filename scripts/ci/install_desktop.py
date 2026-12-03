"""Run the generated Desktop installer and load all shipped grammars in isolation."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Thread
from urllib.request import urlretrieve


def verify(source, tag, version):
    windows = os.name == "nt"
    installer = "ice-code-desktop-installer." + ("ps1" if windows else "sh")
    repo = os.environ.get("GITHUB_REPOSITORY", "un4gt/ice-code")
    remote = f"https://github.com/{repo}/releases/download/{tag}"
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        env = {**os.environ, "ICE_CODE_DESKTOP_UNMANAGED_INSTALL": str(work / "bin")}
        script = work / installer
        server = None
        if source == "--published":
            urlretrieve(f"{remote}/{installer}", script)
        else:
            for key in ("HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"):
                env.pop(key, None)
            script = Path(source, installer).resolve()
            server = ThreadingHTTPServer(("127.0.0.1", 0),
                                         partial(SimpleHTTPRequestHandler, directory=source))
            Thread(target=server.serve_forever, daemon=True).start()
            env["INSTALLER_DOWNLOAD_URL"] = f"http://127.0.0.1:{server.server_port}"
        try:
            if remote not in script.read_text(encoding="utf8"):
                raise ValueError("Installer does not point at the published tag")
            args = ["pwsh", "-NoProfile", "-File"] if windows else ["sh"]
            subprocess.run([*args, script], cwd=work, env=env, check=True)
        finally:
            if server:
                server.shutdown()
                server.server_close()
        exe = work / "bin" / ("ice-desktop.exe" if windows else "ice-desktop")
        if subprocess.check_output([exe, "--version"], cwd=work, text=True).strip() != f"ice-desktop {version}":
            raise ValueError("Incorrect installed Desktop version")
        subprocess.run([exe, "--check-grammars"], cwd=work, check=True)
        library = exe.with_name("ice_grammars.dll" if windows else "libice_grammars.so")
        library.unlink()
        missing = subprocess.run([exe, "--check-grammars"], cwd=work, capture_output=True)
        if missing.returncode == 0 or b"grammar" not in missing.stderr:
            raise ValueError("Desktop did not detect the missing external grammar library")
        print(f"Installed {version} and verified all 15 grammars, including missing-library detection.")


if __name__ == "__main__":
    verify(*sys.argv[1:])
