"""One upgrade script for every host (10-02): it finds its deployment from
where it is placed (<root>/bin/) and takes from HOSTS what that host must be
left with. Example host A keeps its checks (two neighbouring containers
healthy and untouched, IPv4 forwarding off); host B, which runs this
project alone, has no neighbour and Docker's own forwarding. A root that is
not listed is refused before anything is looked at."""
import ast
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "deploy" / "remote-upgrade.py"


def hosts(script):
    """The HOSTS table as the script writes it."""
    found = re.search(r"^HOSTS=(\{.*?^\})$", script, re.M | re.S)
    return ast.literal_eval(found.group(1))


class UpgradeHosts(unittest.TestCase):
    def setUp(self):
        self.script = SCRIPT.read_text()
        compile(self.script, "remote-upgrade.py", "exec")

    def test_the_root_is_where_the_script_is_placed_not_a_fixed_host(self):
        self.assertIn("ROOT=Path(__file__).resolve().parent.parent", self.script)
        self.assertNotIn("ROOT=Path('/", self.script)
        # The only fixed paths left are the keys of the host table.
        code = "\n".join(line for line in self.script.splitlines() if not line.lstrip().startswith("#"))
        self.assertEqual(code.count("/srv"), 1)
        self.assertEqual(code.count("'/opt/gouer'"), 1)

    def test_host_a_keeps_its_neighbours_and_forwarding_and_host_b_has_none(self):
        table = hosts(self.script)
        self.assertEqual(table["/srv/gouer"],
                         {"neighbours": ("neighbour-app-1", "neighbour-app-2"), "forwarding": "0"})
        self.assertEqual(table["/opt/gouer"], {"neighbours": (), "forwarding": None})
        self.assertEqual(set(table), {"/srv/gouer", "/opt/gouer"})

    def test_every_inventory_holds_the_host_to_its_own_expectations(self):
        inventory = self.script[self.script.index("def inventory():"):self.script.index("def backup():")]
        self.assertIn("'neighbours':{name:container(name) for name in HOST['neighbours']}", inventory)
        self.assertIn("HOST['forwarding'] in (None,result['forwarding'])", inventory)
        self.assertIn("*result['neighbours'].values()", inventory)
        self.assertNotIn("neighbour-app", inventory)

    def test_the_neighbours_and_the_forwarding_are_the_same_after_the_upgrade(self):
        upgrade = self.script[self.script.index("elif PHASE=='upgrade':"):]
        self.assertIn("fresh['neighbours']==before['neighbours']", upgrade)
        self.assertIn("after['neighbours']==before['neighbours']", upgrade)
        self.assertIn("assert after['forwarding']==before['forwarding']", upgrade)

    def test_check_looks_and_changes_nothing(self):
        check = self.script[self.script.index("elif PHASE=='check':"):self.script.index("elif PHASE=='launch':")]
        self.assertIn("inventory()", check)
        for writes in ("write_json(", "backup(", "compose.sh", "os.replace", ".open('x"):
            self.assertNotIn(writes, check)
        # It needs no revision or archive digest: it reads the one that runs.
        head = self.script[:self.script.index("RELEASE=")]
        self.assertIn("if PHASE=='check':", head)
        self.assertIn("else:REV,DIGEST=sys.argv[2:4]", head)

    def test_a_root_that_is_not_listed_is_refused_before_anything_else(self):
        root = Path(tempfile.mkdtemp(prefix="gouer-upgrade-host-test-")).resolve()
        try:
            (root / "bin").mkdir()
            placed = root / "bin" / "remote-nf-test.py"
            shutil.copy(SCRIPT, placed)
            for arguments in (["check"], ["stage", "a" * 40, "b" * 64], ["upgrade", "a" * 40, "b" * 64]):
                result = subprocess.run([sys.executable, str(placed), *arguments], capture_output=True, text=True,
                                        timeout=30)
                self.assertNotEqual(result.returncode, 0, arguments)
                self.assertIn("Unknown deployment root", result.stderr, arguments)
            self.assertEqual(sorted(path.name for path in root.iterdir()), ["bin"])
        finally:
            shutil.rmtree(root)


if __name__ == "__main__":
    unittest.main()
