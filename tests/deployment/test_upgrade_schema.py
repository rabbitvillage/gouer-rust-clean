"""Schema numbers in the upgrade template (09-29 wrap-up): after the upgrade
the script expects every migration in migrations/ and every table they create
(schema_versions included); before it, the version the live host runs. The
tables added since that version are named in its comment."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
MIGRATIONS = ROOT / "migrations"
SCRIPT = ROOT / "deploy" / "remote-upgrade.py"
CREATE = re.compile(r"CREATE TABLE (?:IF NOT EXISTS )?([a-z_]+)", re.IGNORECASE)
DROP = re.compile(r"DROP TABLE (?:IF EXISTS )?([a-z_]+)", re.IGNORECASE)


def migrations():
    """(version, file) in order; the file name starts with the four-digit version."""
    return sorted((int(p.name[:4]), p) for p in MIGRATIONS.glob("*.sql"))


def tables(upto=None):
    """The tables that exist after applying the migrations up to a version."""
    names = set()
    for version, path in migrations():
        if upto is not None and version > upto:
            break
        text = path.read_text()
        names |= {n.lower() for n in CREATE.findall(text)}
        names -= {n.lower() for n in DROP.findall(text)}
    return names


def expectation(script, name):
    """(last version, table count) the script asserts for before/after."""
    found = re.search(
        name + r"\['versions'\]==list\(range\(1,(\d+)\)\) and len\(" + name + r"\['tables'\]\)==(\d+)",
        script)
    return int(found.group(1)) - 1, int(found.group(2))


class UpgradeSchema(unittest.TestCase):
    def test_versions_are_consecutive_and_all_registered(self):
        versions = [v for v, _ in migrations()]
        self.assertEqual(versions, list(range(1, len(versions) + 1)))
        registry = (ROOT / "src" / "db" / "mod.rs").read_text()
        for _, path in migrations():
            self.assertIn('include_str!("../../migrations/' + path.name + '")', registry)
        self.assertEqual(registry.count('include_str!("../../migrations/'), len(versions))
        # schema_versions itself is one of the counted tables.
        self.assertIn("schema_versions", tables(1))

    def test_the_upgrade_expects_every_migration_and_table(self):
        script = SCRIPT.read_text()
        compile(script, "remote-upgrade.py", "exec")
        last = len(migrations())
        count = len(tables())
        self.assertEqual(expectation(script, "after"), (last, count))
        self.assertIn("'schema_version':%d,'tables':%d," % (last, count), script)

    def test_the_stage_baseline_matches_its_version_and_names_what_is_new(self):
        script = SCRIPT.read_text()
        base, count = expectation(script, "before")
        self.assertLessEqual(base, len(migrations()))
        self.assertEqual(len(tables(base)), count)
        missing = [name for name in sorted(tables() - tables(base)) if name not in script]
        self.assertEqual(missing, [])


if __name__ == "__main__":
    unittest.main()
