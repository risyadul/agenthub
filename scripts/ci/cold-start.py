"""Measure fresh CLI processes in an isolated home, without latency gates."""

import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

binary = Path("target/release/agenthub" + (".exe" if os.name == "nt" else "")).resolve()
with tempfile.TemporaryDirectory() as temp:
    home = Path(temp).resolve()
    data = home / "runtime data"
    env = dict(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
               LOCALAPPDATA=str(home), PATH=str(binary.parent), DEMO_INPUT="river")
    if os.name == "nt":
        env["SystemRoot"] = os.environ["SystemRoot"]

    def measure(*args):
        start = time.perf_counter_ns()
        subprocess.run([binary, *args], cwd=home, env=env, check=True,
                       stdout=subprocess.DEVNULL, timeout=30)
        return (time.perf_counter_ns() - start) / 1_000_000

    root = ["--data-dir", str(data)]
    measure("init", *root)
    config = home / ("agenthub/config" if os.name == "nt" else ".config/agenthub")
    (config / "mcp.toml").write_text("""schema_version=1
[servers.stdio]
command="agenthub"
args=["--version"]
secret_env={DEMO="env://DEMO_INPUT"}
[servers.remote]
url="https://example.invalid/tools"
secret_headers={Demo="env://DEMO_INPUT"}
""", encoding="utf-8")
    measure("sync", *root)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as report:
        print("### Cold starts (release, 7 fresh processes per command)\n", file=report)
        print("| Command | Median (ms) | First (ms) |\n|---|---:|---:|", file=report)
        for args in [["run-mcp", "stdio"], ["mcp-headers", "remote"], ["status"]]:
            samples = [measure(*args, *root) for _ in range(7)]
            print(f"| {args[0]} | {statistics.median(samples):.2f} | {samples[0]:.2f} |",
                  file=report)
        print("\nrun-mcp includes an agenthub --version child.", file=report)
