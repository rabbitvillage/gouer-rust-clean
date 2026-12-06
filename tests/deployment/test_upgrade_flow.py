"""The upgrade's order (09-30): the business tables and the settings are
compared around the new version's migrations alone, with the old app stopped
and the new one not yet serving. Compared once it served, they had changed
with the points earned by messages queued while it was down, and an upgrade
that had gone well stopped at the check."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "deploy" / "remote-upgrade.py"


class UpgradeFlow(unittest.TestCase):
    def upgrade(self):
        script = SCRIPT.read_text()
        compile(script, "remote-upgrade.py", "exec")
        return script[script.index("elif PHASE=='upgrade':"):]

    def test_the_business_is_compared_around_the_migration_before_serving(self):
        upgrade = self.upgrade()
        stop = upgrade.index("'stop','--timeout'")
        quiet = upgrade.index("quiet=business()")
        migrate = upgrade.index("'run','-T','--rm','--no-deps','app','migrate'")
        migrated = upgrade.index("migrated=business()")
        compared = upgrade.index("for name in PROTECTED:assert migrated['tables'][name]==quiet['tables'][name],name")
        serve = upgrade.index("'up','--detach'")
        self.assertLess(stop, quiet)
        self.assertLess(quiet, migrate)
        self.assertLess(migrate, migrated)
        self.assertLess(migrated, compared)
        self.assertLess(compared, serve)
        self.assertIn("migrated['settings_content']==quiet['settings_content']", upgrade[:serve])

    def test_nothing_compares_them_once_the_new_version_serves(self):
        upgrade = self.upgrade()
        served = upgrade[upgrade.index("'up','--detach'"):]
        self.assertNotIn("['tables'][name]", served)
        self.assertNotIn("['settings_content']", served)

    def test_the_protected_tables_are_the_business_ones(self):
        script = SCRIPT.read_text()
        self.assertIn(
            "PROTECTED=('points','point_entries','member_actions','point_adjustments')",
            script)


if __name__ == "__main__":
    unittest.main()
