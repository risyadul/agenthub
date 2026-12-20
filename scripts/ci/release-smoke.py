"""Smoke a native binary or install from a local release directory, without a browser."""

import argparse
import http.client
import os
from pathlib import Path
import re
import subprocess
import tempfile
import threading


def smoke(home, source, install):
    windows = os.name == "nt"
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "COMSPEC") if k in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), TEMP=str(home), TMP=str(home))
    if windows:
        env.update(LOCALAPPDATA=str(home / "Local"), APPDATA=str(home / "Roaming"))

    def run(*args, **kwargs):
        subprocess.run(args, env=env, cwd=home, check=True, timeout=60, **kwargs)

    binary = source
    if install:
        env.update(AGENTHUB_DOWNLOAD_URL=source.as_uri(), AGENTHUB_NO_MODIFY_PATH="1")
        if windows:
            run("pwsh", "-NoProfile", "-File", source / "install.ps1")
            binary = home / "Local/Programs/agenthub/agenthub.exe"
        else:
            run("sh", source / "install.sh")
            binary = home / ".local/bin/agenthub"

    size = binary.stat().st_size
    print(f"{binary.name}: {size} bytes", flush=True)
    if not 0 < size <= 15_000_000:
        raise SystemExit("Stripped binary must be at most 15 MB (15,000,000 bytes)")
    run(binary, "--version")
    # Doctor reports a missing store in an empty home. Seed one disposable entry.
    run(binary, "init")
    run(binary, "secret", "set", "fixture/TOKEN", input=b"fixture\n")
    run(binary, "doctor")

    with subprocess.Popen([binary, "ui", "--no-open"], cwd=home, env=env,
                          stdout=subprocess.PIPE, text=True) as server:
        timer = threading.Timer(20, server.kill)
        timer.start()
        try:
            # Read only the URL. Never log the one-time code on the next line.
            match = re.fullmatch(r"http://127\.0\.0\.1:([0-9]+)/", server.stdout.readline().strip())
            if not match:
                raise SystemExit("Missing IPv4 loopback URL")
            port = int(match[1])
            host = f"127.0.0.1:{port}"
            client = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            client.request("GET", "/", headers={"Host": host})
            response = client.getresponse()
            html = response.read()
            client.close()
            print(f"GET / Host: {host} -> {response.status}, {len(html)} bytes")
            if response.status != 200 or b'class="relay"' not in html or b'src="/assets/' not in html:
                raise SystemExit("Expected embedded Relay HTML")
        finally:
            timer.cancel()
            server.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", action="store_true")
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        smoke(Path(tmp).resolve(), args.source.resolve(), args.install)
