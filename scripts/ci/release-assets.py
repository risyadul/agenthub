"""Stage cargo-dist outputs for GitHub Releases, with mandatory archive checks."""

from hashlib import sha256
from pathlib import Path
import re
import tomllib


def replace_once(text, marker, replacement):
    if text.count(marker) != 1:
        raise SystemExit(f"Review changed cargo-dist installer template at {marker}")
    return text.replace(marker, replacement)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def move_receipts(script):
    # dist creates receipt directories with inherited permissions. Creating the
    # private config/data root that way makes a subsequent agenthub init fail.
    script, count = re.subn(r'(?m)^( +(?:RECEIPT_HOME=|\$receipt_home = ).*agenthub)"$',
                            r'\1-installer"', script)
    if count != 2:
        raise SystemExit("Review changed cargo-dist receipt paths")
    return script


config = tomllib.loads(Path("dist-workspace.toml").read_text())
dist = Path("target/distrib")
out = Path("release")
out.mkdir()
archives = {}
for target in config["dist"]["targets"]:
    suffix = ".zip" if "windows" in target else ".tar.gz"
    name = f"agenthub-{target}{suffix}"
    (dist / name).rename(out / name)
    archives[name] = digest(out / name)

# dist 0.34 skips SHA-256 when sha256sum is missing, including on older macOS.
shell = (dist / "agenthub-installer.sh").read_text()
start = shell.index("            if ! check_cmd sha256sum; then")
end = shell.index("            _calculated_checksum=", start)
shell = shell[:start] + """            if ! check_cmd sha256sum; then
                need_cmd shasum
                sha256sum() { shasum -a 256 "$@"; }
            fi
""" + shell[end:]
formula = (dist / "agenthub.rb").read_text()
for name, value in archives.items():
    if name not in shell or value not in shell:
        raise SystemExit(f"Missing shell checksum for {name}")
    if name.endswith(".tar.gz") and (name not in formula or value not in formula):
        raise SystemExit(f"Missing Homebrew checksum for {name}")
(out / "install.sh").write_text(move_receipts(shell))
(out / "agenthub.rb").write_text(formula)

# The stock PowerShell installer expands ZIPs without checking the download.
ps = (dist / "agenthub-installer.ps1").read_text()
hashes = "\n".join(f"    '{name}' = '{value}'" for name, value in archives.items()
                   if name.endswith(".zip"))
marker = "Invoke-DownloadFile -client $wc -url $url -path $dir_path"
ps = replace_once(ps, marker, marker + """
  $expected = @{
""" + hashes + """
  }
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $dir_path).Hash -ne $expected[$artifact_name]) {
    throw "Windows Beta archive checksum mismatch"
  }""")
(out / "install.ps1").write_text("# AgentHub for Windows Beta\n" + move_receipts(ps))

sums = "".join(f"{digest(p)}  {p.name}\n" for p in sorted(out.iterdir()))
(out / "SHA256SUMS").write_text(sums)
