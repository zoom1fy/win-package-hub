#!/usr/bin/env python3
"""Prepare a release PR for win-package-hub.

What it does (used by .github/workflows/release-prepare.yml):

1. Reads the current version from ``[workspace.package].version`` in Cargo.toml.
2. Collects Conventional Commits since the last ``vX.Y.Z`` tag.
3. Computes the next version (auto: breaking -> major/minor on 0.x, feat -> minor,
   fix/perf -> patch; or an explicit ``--version`` / forced ``--bump``).
4. Updates every version location: Cargo.toml, Cargo.lock (workspace members),
   apps/desktop/src-tauri/tauri.conf.json, apps/desktop/package.json,
   apps/desktop/package-lock.json and adds a section to CHANGELOG.md.
5. Commits the changes on ``release/vX.Y.Z``, pushes the branch and opens (or
   updates) a pull request via the GitHub CLI.

On a push to main the script skips work when the current manifest version is not
tagged yet (a release PR was just merged; Release Tag workflow will tag it) or
when there are no releasable commits since the last tag.

Only the Python standard library is required (Python 3.11+, for tomllib).
"""

from __future__ import annotations

import argparse
import datetime as dt
import glob
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass
from pathlib import Path

SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
TAG_RE = re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
CONVENTIONAL_RE = re.compile(r"^(?P<type>[A-Za-z]+)(?:\((?P<scope>[^)]+)\))?(?P<bang>!)?:\s*(?P<desc>.+)$")
BREAKING_RE = re.compile(r"^BREAKING[ -]CHANGE:\s*(.+)$", re.MULTILINE)
RELEASE_SUBJECT_RE = re.compile(r"^chore\(release\):\s*v?\d+\.\d+\.\d+\b")

RELEASABLE_TYPES = ("feat", "fix", "perf")
CHANGELOG_GROUPS = [
    ("breaking", "Breaking Changes"),
    ("feat", "Features"),
    ("fix", "Bug Fixes"),
    ("perf", "Performance"),
    ("refactor", "Refactoring"),
]
CHANGELOG_HEADER = """# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

"""


class ReleaseError(RuntimeError):
    """Raised when release preparation cannot proceed."""


@dataclass
class Commit:
    sha: str
    subject: str
    body: str
    type: str
    scope: str | None
    description: str
    breaking: bool
    merge: bool = False
    release_commit: bool = False

    @property
    def short_sha(self) -> str:
        return self.sha[:7]


# --------------------------------------------------------------------------- #
# Pure helpers (covered by scripts/release/tests)
# --------------------------------------------------------------------------- #


def parse_version(value: str) -> tuple[int, int, int]:
    match = SEMVER_RE.match(value.strip())
    if not match:
        raise ReleaseError(f"Invalid version '{value}' (expected X.Y.Z)")
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def bump_version(current: str, bump: str) -> str:
    major, minor, patch = parse_version(current)
    if bump == "major":
        return f"{major + 1}.0.0"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    if bump == "patch":
        return f"{major}.{minor}.{patch + 1}"
    raise ReleaseError(f"Unknown bump type '{bump}'")


def parse_commits(raw: str) -> list[Commit]:
    """Parse ``git log --format=%H%x1f%P%x1f%s%x1f%b%x1e`` output."""
    commits: list[Commit] = []
    for record in raw.split("\x1e"):
        record = record.strip("\n")
        if not record.strip():
            continue
        parts = record.split("\x1f", 3)
        if len(parts) != 4:
            continue
        sha, parents, subject, body = (part.strip() for part in parts)
        if not sha:
            continue
        subject = subject.strip()
        merge = len(parents.split()) > 1
        release_commit = bool(RELEASE_SUBJECT_RE.match(subject))
        match = CONVENTIONAL_RE.match(subject)
        if match:
            commit_type = match.group("type").lower()
            scope = match.group("scope")
            description = match.group("desc").strip()
            breaking_match = BREAKING_RE.search(body or "")
            breaking = bool(match.group("bang")) or bool(breaking_match)
            if breaking_match and not match.group("bang"):
                description = description or breaking_match.group(1).strip()
        else:
            commit_type = "other"
            scope = None
            description = subject
            breaking = bool(BREAKING_RE.search(body or ""))
        commits.append(
            Commit(
                sha=sha,
                subject=subject,
                body=body,
                type=commit_type,
                scope=scope,
                description=description,
                breaking=breaking,
                merge=merge,
                release_commit=release_commit,
            )
        )
    return commits


def is_releasable(commit: Commit) -> bool:
    return not commit.merge and not commit.release_commit


def compute_auto_bump(commits: list[Commit], current_version: str) -> str | None:
    relevant = [commit for commit in commits if is_releasable(commit)]
    if not relevant:
        return None
    current_major, _, _ = parse_version(current_version)
    if any(commit.breaking for commit in relevant):
        # While the project is pre-1.0, breaking changes bump the minor version.
        return "major" if current_major >= 1 else "minor"
    if any(commit.type == "feat" for commit in relevant):
        return "minor"
    if any(commit.type in ("fix", "perf") for commit in relevant):
        return "patch"
    return None


def _changelog_group(commit: Commit) -> str | None:
    if commit.breaking:
        return "breaking"
    if commit.type in ("feat", "fix", "perf", "refactor"):
        return commit.type
    return None


def render_changelog_section(version: str, date: str, commits: list[Commit]) -> str:
    grouped: dict[str, list[Commit]] = {key: [] for key, _ in CHANGELOG_GROUPS}
    for commit in commits:
        if not is_releasable(commit):
            continue
        group = _changelog_group(commit)
        if group:
            grouped[group].append(commit)

    lines = [f"## [{version}] - {date}", ""]
    has_entries = False
    for key, title in CHANGELOG_GROUPS:
        entries = grouped[key]
        if not entries:
            continue
        has_entries = True
        lines.append(f"### {title}")
        lines.append("")
        for commit in entries:
            prefix = f"**{commit.scope}:** " if commit.scope else ""
            lines.append(f"- {prefix}{commit.description} ({commit.short_sha})")
        lines.append("")
    if not has_entries:
        lines.append("- Maintenance release.")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def insert_into_changelog(existing: str | None, section: str) -> str:
    if not existing:
        return CHANGELOG_HEADER + section
    match = re.search(r"^## \[", existing, re.MULTILINE)
    if match:
        before = existing[: match.start()].rstrip() + "\n\n"
        after = existing[match.start() :]
        return before + section.rstrip() + "\n\n" + after
    return existing.rstrip() + "\n\n" + section


def build_pr_body(version: str, previous_version: str, section: str, last_tag: str | None) -> str:
    base = f"`{last_tag}`" if last_tag else "the initial commit"
    return (
        f"## Release v{version}\n\n"
        f"Automated release preparation: **v{previous_version} → v{version}** "
        f"(changes since {base}).\n\n"
        f"{section}\n"
        "---\n\n"
        "### What happens when this PR is merged\n\n"
        "1. CI runs on `main`.\n"
        f"2. The **Release Tag** workflow creates tag `v{version}` (if missing) and calls **Release**.\n"
        f"3. **Release** builds `win-package-hub.exe`, `win-package-hub-helper.exe`, "
        "`Microsoft.Management.Deployment.winmd`, zips them and publishes a GitHub Release "
        "with `SHA256SUMS.txt`.\n\n"
        "### Checklist\n\n"
        "- [ ] Version and changelog look correct\n"
        "- [ ] CI is green (add the `RELEASE_PR_TOKEN` secret so CI runs on auto-created PRs)\n"
        "- [ ] Manual/UAC checks for this release are planned if the helper changed\n"
    )


# --------------------------------------------------------------------------- #
# File updates
# --------------------------------------------------------------------------- #


def read_workspace_version(repo: Path) -> str:
    with (repo / "Cargo.toml").open("rb") as handle:
        data = tomllib.load(handle)
    version = data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(version, str):
        raise ReleaseError("Cargo.toml has no [workspace.package].version")
    return version


def workspace_package_names(repo: Path) -> set[str]:
    with (repo / "Cargo.toml").open("rb") as handle:
        data = tomllib.load(handle)
    names: set[str] = set()
    for pattern in data.get("workspace", {}).get("members", []):
        for manifest in glob.glob(str(repo / pattern / "Cargo.toml")):
            with open(manifest, "rb") as handle:
                pkg = tomllib.load(handle).get("package", {})
            name = pkg.get("name")
            if isinstance(name, str):
                names.add(name)
    if not names:
        raise ReleaseError("No workspace packages found in Cargo.toml members")
    return names


def replace_workspace_version(repo: Path, old: str, new: str) -> bool:
    path = repo / "Cargo.toml"
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    in_section = False
    for index, line in enumerate(lines):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            in_section = header.group(1).strip() == "workspace.package"
            continue
        if in_section:
            match = re.match(r'^(\s*version\s*=\s*")([^"]+)(")', line)
            if match:
                if match.group(2) != old:
                    raise ReleaseError(f"Cargo.toml has version {match.group(2)}, expected {old}")
                lines[index] = line[: match.start(2)] + new + line[match.end(2) :]
                path.write_text("".join(lines), encoding="utf-8", newline="")
                return True
    raise ReleaseError("Could not find version in [workspace.package] of Cargo.toml")


def update_cargo_lock(repo: Path, package_names: set[str], old: str, new: str) -> int:
    path = repo / "Cargo.lock"
    if not path.exists():
        raise ReleaseError("Cargo.lock is missing")
    text = path.read_text(encoding="utf-8")
    parts = re.split(r"(?m)(?=^\[\[package\]\]\s*$)", text)
    updated = 0
    seen: set[str] = set()
    for index, part in enumerate(parts):
        if not part.startswith("[[package]]"):
            continue
        name_match = re.search(r'^name = "([^"]+)"\s*$', part, re.MULTILINE)
        if not name_match or name_match.group(1) not in package_names:
            continue
        name = name_match.group(1)
        version_match = re.search(r'^version = "([^"]+)"\s*$', part, re.MULTILINE)
        if not version_match:
            continue
        if version_match.group(1) != old:
            raise ReleaseError(f"Cargo.lock package {name} has version {version_match.group(1)}, expected {old}")
        parts[index] = part[: version_match.start(1)] + new + part[version_match.end(1) :]
        updated += 1
        seen.add(name)
    missing = package_names - seen
    if missing:
        raise ReleaseError(f"Workspace packages not found in Cargo.lock: {sorted(missing)}")
    path.write_text("".join(parts), encoding="utf-8", newline="")
    return updated


def _replace_json_string_version(path: Path, old: str, new: str, *, first_only: bool = True) -> bool:
    text = path.read_text(encoding="utf-8")
    pattern = re.compile(r'("version"\s*:\s*")' + re.escape(old) + r'(")')
    replaced, count = pattern.subn(rf"\g<1>{new}\g<2>", text, count=1 if first_only else 0)
    if count == 0:
        raise ReleaseError(f'No "version": "{old}" found in {path}')
    path.write_text(replaced, encoding="utf-8", newline="")
    return True


def update_tauri_conf(repo: Path, old: str, new: str) -> None:
    path = repo / "apps/desktop/src-tauri/tauri.conf.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("version") != old:
        raise ReleaseError(f"tauri.conf.json version is {data.get('version')}, expected {old}")
    _replace_json_string_version(path, old, new)
    if json.loads(path.read_text(encoding="utf-8")).get("version") != new:
        raise ReleaseError("Failed to update tauri.conf.json version")


def update_package_json(repo: Path, old: str, new: str) -> None:
    path = repo / "apps/desktop/package.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("version") != old:
        raise ReleaseError(f"package.json version is {data.get('version')}, expected {old}")
    _replace_json_string_version(path, old, new)
    if json.loads(path.read_text(encoding="utf-8")).get("version") != new:
        raise ReleaseError("Failed to update package.json version")


def update_package_lock(repo: Path, old: str, new: str) -> None:
    path = repo / "apps/desktop/package-lock.json"
    if not path.exists():
        return
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("version") != old:
        raise ReleaseError(f"package-lock.json version is {data.get('version')}, expected {old}")
    if data.get("packages", {}).get("", {}).get("version") != old:
        raise ReleaseError(f'package-lock.json packages[""].version is not {old}')
    text = path.read_text(encoding="utf-8")
    # 1) top-level "version"
    text, count = re.subn(r'("version"\s*:\s*")' + re.escape(old) + r'(")', rf"\g<1>{new}\g<2>", text, count=1)
    if count != 1:
        raise ReleaseError("Could not update top-level version in package-lock.json")
    # 2) packages[""].version — the first entry inside "packages" is the root package.
    packages_at = text.find('"packages": {')
    if packages_at < 0:
        raise ReleaseError("package-lock.json has no packages map")
    head, tail = text[:packages_at], text[packages_at:]
    tail, count = re.subn(r'("version"\s*:\s*")' + re.escape(old) + r'(")', rf"\g<1>{new}\g<2>", tail, count=1)
    if count != 1:
        raise ReleaseError('Could not update packages[""].version in package-lock.json')
    path.write_text(head + tail, encoding="utf-8", newline="")
    updated = json.loads(path.read_text(encoding="utf-8"))
    if updated.get("version") != new or updated.get("packages", {}).get("", {}).get("version") != new:
        raise ReleaseError("package-lock.json validation failed after update")


# --------------------------------------------------------------------------- #
# Git / GitHub helpers
# --------------------------------------------------------------------------- #


def run(cmd: list[str], *, check: bool = True, capture: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(cmd, text=True, capture_output=capture, encoding="utf-8", errors="replace")
    if check and result.returncode != 0:
        stderr = (result.stderr or "").strip()
        stdout = (result.stdout or "").strip()
        raise ReleaseError(f"Command failed ({result.returncode}): {' '.join(cmd)}\n{stderr or stdout}")
    return result


def git_output(*args: str) -> str:
    return run(["git", *args]).stdout.strip()


def tag_exists(tag: str) -> bool:
    return run(["git", "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}"], check=False).returncode == 0


def highest_version_tag() -> str | None:
    tags = run(["git", "tag", "--list", "v*"]).stdout.splitlines()
    parsed: list[tuple[tuple[int, int, int], str]] = []
    for tag in tags:
        match = TAG_RE.match(tag.strip())
        if match:
            parsed.append((tuple(int(part) for part in match.groups()), tag.strip()))  # type: ignore[arg-type]
    if not parsed:
        return None
    parsed.sort(key=lambda item: item[0])
    return parsed[-1][1]


def read_commits(rev_range: str | None) -> list[Commit]:
    format_arg = "--format=%H%x1f%P%x1f%s%x1f%b%x1e"
    args = ["git", "log", format_arg]
    if rev_range:
        args.append(rev_range)
    result = run(args, check=False)
    if result.returncode != 0:
        return []
    return parse_commits(result.stdout)


def set_output(key: str, value: str) -> None:
    print(f"{key}={value}")
    output_path = os.environ.get("GITHUB_OUTPUT")
    if output_path:
        with open(output_path, "a", encoding="utf-8") as handle:
            handle.write(f"{key}={value}\n")


def write_step_summary(markdown: str) -> None:
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as handle:
            handle.write(markdown + "\n")


def skip(reason: str) -> int:
    print(f"Release preparation skipped: {reason}")
    set_output("has_changes", "false")
    set_output("reason", reason)
    write_step_summary(f"### Release preparation skipped\n\n{reason}\n")
    return 0


def publish_pull_request(branch: str, base: str, version: str, body: str) -> str:
    if not os.environ.get("GH_TOKEN"):
        raise ReleaseError("GH_TOKEN is required to open or update the release pull request")
    run(["git", "config", "user.name", "github-actions[bot]"])
    run(["git", "config", "user.email", "41898282+github-actions[bot]@users.noreply.github.com"])
    run(["git", "checkout", "-B", branch])
    changed_paths = [
        "Cargo.toml",
        "Cargo.lock",
        "apps/desktop/src-tauri/tauri.conf.json",
        "apps/desktop/package.json",
        "apps/desktop/package-lock.json",
        "CHANGELOG.md",
    ]
    existing = [path for path in changed_paths if (Path.cwd() / path).exists()]
    run(["git", "add", "--", *existing])
    run(["git", "commit", "-m", f"chore(release): v{version}"])
    run(["git", "push", "--force", "origin", f"HEAD:refs/heads/{branch}"])

    body_fd, body_path = tempfile.mkstemp(prefix="win-package-hub-release-pr-", suffix=".md")
    try:
        with os.fdopen(body_fd, "w", encoding="utf-8") as handle:
            handle.write(body)
        open_prs_raw = run(
            ["gh", "pr", "list", "--head", branch, "--base", base, "--state", "open", "--json", "number,url"]
        ).stdout
        open_prs = json.loads(open_prs_raw or "[]")
        if open_prs:
            number = open_prs[0]["number"]
            run(["gh", "pr", "edit", str(number), "--body-file", body_path])
            pr_url = str(open_prs[0]["url"])
            print(f"Updated existing release PR #{number}: {pr_url}")
        else:
            created = run(
                [
                    "gh",
                    "pr",
                    "create",
                    "--base",
                    base,
                    "--head",
                    branch,
                    "--title",
                    f"chore(release): v{version}",
                    "--body-file",
                    body_path,
                ]
            ).stdout.strip()
            pr_url = created.splitlines()[-1].strip() if created else ""
            print(f"Opened release PR: {pr_url}")
    finally:
        try:
            os.unlink(body_path)
        except OSError:
            pass

    # Close superseded open release PRs (other release/v* branches).
    all_open_raw = run(
        ["gh", "pr", "list", "--base", base, "--state", "open", "--limit", "50", "--json", "number,headRefName,url"]
    ).stdout
    for pr in json.loads(all_open_raw or "[]"):
        head = pr.get("headRefName", "")
        if head.startswith("release/v") and head != branch:
            run(["gh", "pr", "close", str(pr["number"]), "--comment", f"Superseded by {pr_url}."], check=False)
            print(f"Closed superseded release PR #{pr['number']} ({head})")
    return pr_url


# --------------------------------------------------------------------------- #
# Entry point
# --------------------------------------------------------------------------- #


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Prepare a win-package-hub release PR from Conventional Commits")
    parser.add_argument("--repo-dir", default=os.environ.get("REPO_DIR", "."), help="Repository root")
    parser.add_argument(
        "--bump",
        choices=["auto", "patch", "minor", "major"],
        default=os.environ.get("BUMP", "auto"),
        help="Version bump mode (auto = from Conventional Commits)",
    )
    parser.add_argument(
        "--version",
        default=os.environ.get("EXPLICIT_VERSION", ""),
        help="Explicit version X.Y.Z (overrides --bump)",
    )
    parser.add_argument("--base", default=os.environ.get("BASE_BRANCH", "main"), help="Base branch for the PR")
    parser.add_argument("--dry-run", action="store_true", default=os.environ.get("DRY_RUN", "").lower() in ("1", "true", "yes"))
    parser.add_argument("--no-git", action="store_true", help="Only update files; do not commit, push or open a PR")
    parser.add_argument("--notes-file", default="", help="Optional path to write the release notes section to")
    parser.add_argument("--date", default="", help="Override release date (YYYY-MM-DD), for tests")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    repo = Path(args.repo_dir).resolve()
    os.chdir(repo)

    current = read_workspace_version(repo)
    bump = args.bump
    explicit = (args.version or "").strip()
    if explicit.startswith("v"):
        explicit = explicit[1:]
    if explicit:
        parse_version(explicit)

    last_tag = highest_version_tag()
    current_tag = f"v{current}"
    current_is_tagged = tag_exists(current_tag)

    # Auto mode: wait for Release Tag to tag the merged version, or skip when
    # there is nothing user-facing since the last tag. Applies to dry-run too, so
    # a dry-run mirrors what the workflow would actually do.
    if not explicit and bump == "auto":
        if not current_is_tagged:
            return skip(
                f"version {current} is not tagged yet ({current_tag} missing) — "
                "a merged release PR is waiting for the Release Tag workflow"
            )

    base_tag = current_tag if current_is_tagged else last_tag
    commits = read_commits(f"{base_tag}..HEAD" if base_tag else None)

    if explicit:
        next_version = explicit
        previous_version = current
    else:
        if bump == "auto":
            auto = compute_auto_bump(commits, current)
            if auto is None:
                return skip(f"no releasable Conventional Commits since {base_tag or 'the initial commit'}")
            bump = auto
        previous_version = current
        next_version = bump_version(current, bump)

    if parse_version(next_version) <= parse_version(current):
        raise ReleaseError(f"Next version {next_version} must be greater than current version {current}")

    date = args.date or dt.datetime.now(dt.timezone.utc).date().isoformat()
    section = render_changelog_section(next_version, date, commits)
    changelog_path = repo / "CHANGELOG.md"
    new_changelog = insert_into_changelog(
        changelog_path.read_text(encoding="utf-8") if changelog_path.exists() else None, section
    )
    pr_body = build_pr_body(next_version, previous_version, section, base_tag)
    branch = f"release/v{next_version}"
    tag = f"v{next_version}"

    if args.dry_run:
        print(f"[dry-run] {previous_version} -> {next_version} (bump={bump}, branch={branch})")
        print(section)
        set_output("has_changes", "true")
        set_output("dry_run", "true")
        set_output("previous_version", previous_version)
        set_output("version", next_version)
        set_output("tag", tag)
        set_output("branch", branch)
        write_step_summary(f"### Dry run: v{next_version} (from v{previous_version})\n\n{section}\n")
        return 0

    # Update every version location. Compute everything before writing so a
    # validation failure leaves the checkout untouched.
    names = workspace_package_names(repo)
    replace_workspace_version(repo, current, next_version)
    lock_count = update_cargo_lock(repo, names, current, next_version)
    update_tauri_conf(repo, current, next_version)
    update_package_json(repo, current, next_version)
    update_package_lock(repo, current, next_version)
    changelog_path.write_text(new_changelog, encoding="utf-8", newline="")
    if args.notes_file:
        notes_path = Path(args.notes_file)
        notes_path.parent.mkdir(parents=True, exist_ok=True)
        notes_path.write_text(section, encoding="utf-8", newline="")
    print(f"Updated version {current} -> {next_version} (Cargo.lock packages: {lock_count})")

    set_output("has_changes", "true")
    set_output("dry_run", "false")
    set_output("previous_version", previous_version)
    set_output("version", next_version)
    set_output("tag", tag)
    set_output("branch", branch)
    set_output("bump", bump)

    if args.no_git:
        print("--no-git: files updated; skipping commit, push and pull request")
        write_step_summary(f"### Prepared v{next_version} (no git/publish)\n\n{section}\n")
        return 0

    pr_url = publish_pull_request(branch, args.base, next_version, pr_body)
    set_output("pr_url", pr_url)
    write_step_summary(
        f"### Release PR for v{next_version} (from v{previous_version}, bump: {bump})\n\n"
        f"Branch: `{branch}`  \nPull request: {pr_url}\n\n{section}\n"
    )
    print(f"Release v{next_version} prepared: {pr_url}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ReleaseError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        sys.exit(1)
