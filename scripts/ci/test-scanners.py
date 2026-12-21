"""Run both CI gates against a disposable history. Never print scanner content."""

import os
from pathlib import Path
import random
import string
import subprocess
import sys
import tempfile

CI = Path(__file__).resolve().parent
PUBLIC = [
    "https://api.github.com/users/<name>",
    "/home/linuxbrew/.linuxbrew/bin/agenthub",
    "resolvedUrls.local[0]",
    r"C:\Users\Jane Doe\AppData\Local\bin",
]
PRIVATE = [
    "/" + "Users/fixture-person/code",
    "/" + "Volumes/fixture-volume/repo",
    "C:\\" + "Users\\fixture-person\\data",
    "fixture-workstation" + ".local",
    "fictional-private-lab",
    "username" + ' = "fixture-person"',
]


def exercise(repo, binary):
    # Never inherit a repository, hooks, user identity or a real denylist.
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(HOME=str(repo), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               BANNED_IDENTIFIERS=PRIVATE[4])

    def run(*args, expected=0):
        with tempfile.TemporaryFile() as output:
            result = subprocess.run(args, cwd=repo, env=env, stdout=output, stderr=subprocess.STDOUT)
            output.seek(0)
            captured = output.read().decode("utf-8", errors="replace")
        if result.returncode != expected:
            raise RuntimeError(f"{Path(args[0]).name} exited {result.returncode}, expected {expected}")
        return captured

    def git(*args):
        return run("git", *args).strip()

    def commit(label):
        git("add", ".")
        git("commit", "-q", "--allow-empty", "-m", "test: " + label)

    def secret():
        # Stable synthetic syntax without storing a token in source or logs.
        rng = random.Random(31)
        token = "gh" + "p_" + "".join(rng.choices(string.ascii_letters + string.digits, k=36))
        (repo / "fixture.txt").write_text(f'github_token = "{token}"\n', encoding="utf-8")

    def scan(label, expected):
        run(CI / "scan-secrets.sh", binary, "base..HEAD", expected=expected)
        print(f"{label} — Gitleaks exit {expected}")

    def hygiene(expected, locations=""):
        output = run(CI / "check-public-hygiene.sh", "base..HEAD", expected=expected)
        if output != locations:
            raise RuntimeError("Hygiene output did not match the expected locations exactly")
        print(f"Hygiene exit {expected} — {len(output.splitlines())} locations, no matched text")

    git("init", "-q", "-b", "main")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "fixture@example.invalid")
    commit("base")
    git("branch", "base")

    git("switch", "-q", "-c", "long")
    for _ in range(30):
        commit("clean")
    secret()
    commit("commit 31")
    scan("Commit 31", 1)

    git("switch", "-q", "-c", "side", "base")
    secret()
    commit("side only")
    (repo / "fixture.txt").unlink()
    commit("remove before merge")
    git("switch", "-q", "main")
    commit("first parent")
    git("merge", "--no-ff", "-q", "side", "-m", "test: merge side")
    scan("Side history only", 1)

    git("switch", "-q", "-c", "clean", "base")
    (repo / "public.txt").write_text("\n".join(PUBLIC) + "\n", encoding="utf-8")
    commit("public examples")
    scan("Public examples", 0)
    hygiene(0)

    git("switch", "-q", "-c", "other", "base")
    commit("clean side")
    git("switch", "-q", "clean")
    git("merge", "--no-ff", "--no-commit", "other")
    secret()
    commit("merge only")
    scan("Merge changes only", 1)

    git("switch", "-q", "-c", "privacy", "base")
    sample = repo / "sample.txt"
    sample.write_text("safe\n" + "\n".join(PRIVATE) + "\n", encoding="utf-8")
    commit("private patterns")
    sha = git("rev-parse", "HEAD")
    sample.unlink()
    commit("remove from tip")
    hygiene(1, "".join(f"{sha} sample.txt:{n} private data pattern\n" for n in range(2, 8)))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="agenthub-scanners-") as directory:
        repo = Path(directory).resolve()
        if CI.parents[1] in repo.parents:
            raise RuntimeError("Select a temporary directory outside the worktree")
        exercise(repo, Path(sys.argv[1]).resolve(strict=True))
