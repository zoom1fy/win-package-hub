"""Unit tests for scripts/release (run: python -m unittest discover -s scripts/release/tests -v)."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS_DIR))

import extract_notes  # noqa: E402
import prepare_release as pr  # noqa: E402


def make_commit(sha: str, subject: str, body: str = "", parents: str = "parent") -> str:
    return f"{sha}\x1f{parents}\x1f{subject}\x1f{body}\x1e"


class VersionTests(unittest.TestCase):
    def test_parse_and_bump(self) -> None:
        self.assertEqual(pr.parse_version("1.2.3"), (1, 2, 3))
        self.assertEqual(pr.bump_version("0.1.0", "patch"), "0.1.1")
        self.assertEqual(pr.bump_version("0.1.0", "minor"), "0.2.0")
        self.assertEqual(pr.bump_version("1.9.9", "major"), "2.0.0")
        with self.assertRaises(pr.ReleaseError):
            pr.parse_version("1.2")
        with self.assertRaises(pr.ReleaseError):
            pr.parse_version("v1.2.3")
        with self.assertRaises(pr.ReleaseError):
            pr.bump_version("1.0.0", "auto")


class CommitTests(unittest.TestCase):
    def test_parse_commits_and_auto_bump(self) -> None:
        raw = "".join(
            [
                make_commit("a" * 40, "feat(ui): add source filter"),
                make_commit("b" * 40, "fix: stale installed list"),
            ]
        )
        commits = pr.parse_commits(raw)
        self.assertEqual([c.type for c in commits], ["feat", "fix"])
        self.assertEqual(commits[0].scope, "ui")
        self.assertEqual(pr.compute_auto_bump(commits, "0.1.0"), "minor")

        fixes = pr.parse_commits(make_commit("c" * 40, "perf(runtime): speed up refresh"))
        self.assertEqual(pr.compute_auto_bump(fixes, "0.1.0"), "patch")

        docs_only = pr.parse_commits(
            "".join(
                [
                    make_commit("d" * 40, "docs: update readme"),
                    make_commit("e" * 40, "chore(ci): tweak workflow"),
                    make_commit("f" * 40, "chore(release): v0.1.0"),
                    make_commit("1" * 40, "Merge pull request #1 from x/y", parents="p1 p2"),
                    make_commit("2" * 40, "random non-conventional commit"),
                ]
            )
        )
        self.assertIsNone(pr.compute_auto_bump(docs_only, "0.1.0"))

    def test_breaking_change_rules(self) -> None:
        bang = pr.parse_commits(make_commit("a" * 40, "feat(api)!: drop legacy endpoint"))
        self.assertTrue(bang[0].breaking)
        self.assertEqual(pr.compute_auto_bump(bang, "0.4.0"), "minor")  # pre-1.0: minor
        self.assertEqual(pr.compute_auto_bump(bang, "1.4.0"), "major")

        footer = pr.parse_commits(
            make_commit("b" * 40, "feat: new installer", body="Details\n\nBREAKING CHANGE: config format changed")
        )
        self.assertTrue(footer[0].breaking)
        self.assertEqual(pr.compute_auto_bump(footer, "0.4.0"), "minor")

    def test_parse_handles_missing_trailing_separator(self) -> None:
        commits = pr.parse_commits(f"{'c' * 40}\x1f\x1ffix: no trailing record separator\x1f")
        self.assertEqual(len(commits), 1)
        self.assertEqual(commits[0].description, "no trailing record separator")


class ChangelogTests(unittest.TestCase):
    def test_render_groups_and_maintenance(self) -> None:
        commits = pr.parse_commits(
            "".join(
                [
                    make_commit("a" * 40, "feat(ui): add source filter"),
                    make_commit("b" * 40, "fix: stale installed list"),
                    make_commit("c" * 40, "feat(api)!: drop legacy endpoint"),
                    make_commit("d" * 40, "chore: internal cleanup"),
                ]
            )
        )
        section = pr.render_changelog_section("0.2.0", "2027-01-01", commits)
        self.assertTrue(section.startswith("## [0.2.0] - 2027-01-01\n"))
        self.assertIn("### Features\n\n- **ui:** add source filter (aaaaaaa)", section)
        self.assertIn("### Bug Fixes\n\n- stale installed list (bbbbbbb)", section)
        self.assertIn("### Breaking Changes\n\n- **api:** drop legacy endpoint (ccccccc)", section)
        self.assertNotIn("internal cleanup", section)

        maintenance = pr.render_changelog_section("0.2.1", "2027-01-01", [])
        self.assertIn("- Maintenance release.", maintenance)

    def test_insert_into_changelog(self) -> None:
        existing = "# Changelog\n\nIntro.\n\n## [0.1.0] - 2026-12-31\n\n- Initial.\n"
        section = "## [0.2.0] - 2027-01-01\n\n### Features\n\n- New thing (abcdef0)\n"
        merged = pr.insert_into_changelog(existing, section)
        self.assertLess(merged.index("## [0.2.0]"), merged.index("## [0.1.0]"))
        self.assertIn("Intro.", merged)

        fresh = pr.insert_into_changelog(None, section)
        self.assertTrue(fresh.startswith("# Changelog\n"))
        self.assertIn("Keep a Changelog", fresh)
        self.assertIn("## [0.2.0]", fresh)

    def test_extract_notes(self) -> None:
        changelog = (
            "# Changelog\n\n"
            "## [0.2.0] - 2027-01-01\n\n### Features\n\n- New thing (abcdef0)\n\n"
            "## [0.1.0] - 2026-12-31\n\n- Initial.\n"
        )
        notes = extract_notes.extract_section(changelog, "0.2.0")
        self.assertTrue(notes.startswith("## win-package-hub v0.2.0\n"))
        self.assertIn("New thing", notes)
        self.assertNotIn("Initial.", notes)
        self.assertEqual(extract_notes.extract_section(changelog, "9.9.9"), "")
        self.assertIn("Initial.", extract_notes.extract_section(changelog, "v0.1.0"))


class FileUpdateTests(unittest.TestCase):
    def _write_fixture(self, root: Path) -> None:
        (root / "crates/demo-core").mkdir(parents=True)
        (root / "apps/desktop/src-tauri").mkdir(parents=True)
        (root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/demo-core"]\n\n[workspace.package]\nversion = "0.1.0"\nedition = "2021"\n',
            encoding="utf-8",
        )
        (root / "crates/demo-core/Cargo.toml").write_text(
            '[package]\nname = "demo-core"\nversion.workspace = true\n', encoding="utf-8"
        )
        (root / "Cargo.lock").write_text(
            'version = 4\n\n'
            '[[package]]\nname = "demo-core"\nversion = "0.1.0"\ndependencies = []\n\n'
            '[[package]]\nname = "external-dep"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        (root / "apps/desktop/src-tauri/tauri.conf.json").write_text(
            '{\n  "productName": "demo",\n  "version": "0.1.0",\n  "bundle": {\n    "icon": ["icons/icon.ico"]\n  }\n}\n',
            encoding="utf-8",
        )
        (root / "apps/desktop/package.json").write_text(
            '{\n  "name": "demo",\n  "version": "0.1.0",\n  "private": true\n}\n', encoding="utf-8"
        )
        (root / "apps/desktop/package-lock.json").write_text(
            '{\n  "name": "demo",\n  "version": "0.1.0",\n  "lockfileVersion": 3,\n  "packages": {\n'
            '    "": {\n      "name": "demo",\n      "version": "0.1.0"\n    },\n'
            '    "node_modules/external-dep": {\n      "version": "0.1.0"\n    }\n  }\n}\n',
            encoding="utf-8",
        )

    def test_all_version_locations_updated_without_touching_dependencies(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_fixture(root)
            self.assertEqual(pr.read_workspace_version(root), "0.1.0")
            names = pr.workspace_package_names(root)
            self.assertEqual(names, {"demo-core"})

            self.assertTrue(pr.replace_workspace_version(root, "0.1.0", "0.2.0"))
            self.assertEqual(pr.read_workspace_version(root), "0.2.0")
            self.assertEqual(pr.update_cargo_lock(root, names, "0.1.0", "0.2.0"), 1)
            lock_text = (root / "Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "demo-core"\nversion = "0.2.0"', lock_text)
            self.assertIn('name = "external-dep"\nversion = "0.1.0"', lock_text)

            pr.update_tauri_conf(root, "0.1.0", "0.2.0")
            pr.update_package_json(root, "0.1.0", "0.2.0")
            pr.update_package_lock(root, "0.1.0", "0.2.0")

            self.assertEqual(
                json.loads((root / "apps/desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"],
                "0.2.0",
            )
            self.assertEqual(
                json.loads((root / "apps/desktop/package.json").read_text(encoding="utf-8"))["version"], "0.2.0"
            )
            pkg_lock = json.loads((root / "apps/desktop/package-lock.json").read_text(encoding="utf-8"))
            self.assertEqual(pkg_lock["version"], "0.2.0")
            self.assertEqual(pkg_lock["packages"][""]["version"], "0.2.0")
            self.assertEqual(pkg_lock["packages"]["node_modules/external-dep"]["version"], "0.1.0")

    def test_old_version_mismatch_raises(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_fixture(root)
            (root / "apps/desktop/src-tauri/tauri.conf.json").write_text('{"version": "9.9.9"}\n', encoding="utf-8")
            with self.assertRaises(pr.ReleaseError):
                pr.update_tauri_conf(root, "0.1.0", "0.2.0")
            with self.assertRaises(pr.ReleaseError):
                pr.update_cargo_lock(root, {"demo-core", "missing-pkg"}, "0.1.0", "0.2.0")


if __name__ == "__main__":
    unittest.main()
