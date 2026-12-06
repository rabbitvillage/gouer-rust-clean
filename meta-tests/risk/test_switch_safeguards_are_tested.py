"""試跑切換 (deploy/remote-switch.py) 的每一道保險都有測試在看著嗎？

Each case takes one safeguard out of a copy of the script and runs the test
that is supposed to notice. The test must fail on the copy and pass on the
script as it is; a safeguard that can be removed with every test still passing
is not tested."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "deploy" / "remote-switch.py"
TESTS = "tests.deployment.test_switch.Switch."

# (what is taken out, the text it replaces, what replaces it, the test that must notice)
SAFEGUARDS = [
    ("the wait for the bot lease",
     "    try:\n        waited = leases_given_up(site)\n    except (RuntimeError, Refused) as error:\n"
     "        if not insist:\n            return waited, str(error)\n",
     "    waited = 0.0\n",
     "test_a_lease_that_was_not_given_up_is_waited_for_before_anything_starts"),
    ("the refusal to start the new one while someone else holds the lease",
     "        if not insist:\n            return waited, str(error)\n",
     "        pass\n",
     "test_someone_else_holding_the_lease_starts_nothing_new_and_the_first_comes_back"),
    ("stopping the first before the second is started",
     "    stop(site, leaving)\n    waited, problem = take_over(site, taking, insist, seen)\n",
     "    waited, problem = take_over(site, taking, insist, seen)\n    stop(site, leaving)\n",
     "test_switch_backs_up_stops_the_first_waits_for_the_lease_and_starts_the_second"),
    ("the backup before the switch",
     "    saved = backup(site)\n    site.keep_log(FIRST, 'first')\n",
     "    saved = {'file': 'none'}\n    site.keep_log(FIRST, 'first')\n",
     "test_switch_backs_up_stops_the_first_waits_for_the_lease_and_starts_the_second"),
    ("coming back when the second never gets ready",
     "        home, lost = hand_over(site, SECOND, FIRST, insist=True)\n",
     "        home, lost = {'seconds_until_started': None, 'seconds_until_ready': None}, 'left where it was'\n",
     "test_a_second_container_that_never_gets_ready_is_left_by_itself"),
    ("noticing a second container that exits",
     "        if not running(container) or container.get('RestartCount', 0) != restarts:\n"
     "            return 'it stopped or was restarted'\n",
     "",
     "test_a_second_container_that_exits_is_left_by_itself"),
    ("the comparison of the second container with the first",
     "        require(not found['fields'] and not found['critical'],\n"
     "                'The second container is not set up as the first: ' + ', '.join(found['fields'] + found['critical']))\n",
     "",
     "test_prepare_refuses_and_removes_a_second_container_not_set_up_as_the_first"),
    ("the same bot and database in both containers",
     "        'critical': sorted(key for key in CRITICAL if key not in one or one.get(key) != two.get(key)),\n",
     "        'critical': [],\n",
     "test_prepare_refuses_another_bot_or_database_by_name_without_the_value"),
    ("only the application in the second project",
     "        require(project_containers(site) == [SECOND], 'The second project holds more than the application.')\n",
     "",
     "test_prepare_removes_everything_when_the_second_project_holds_more_than_the_application"),
    ("the refusal of a version that changes the schema",
     "    require(wanted == versions(site), 'This version changes the schema; use the plain upgrade.')\n",
     "",
     "test_prepare_refuses_a_version_that_changes_the_schema_before_creating_anything"),
    ("the refusal of settings changed since prepare",
     "    require(hashes(site) == was['hashes'], 'The private settings changed since prepare; discard and prepare again.')\n",
     "",
     "test_switch_refuses_settings_changed_since_prepare_and_an_unprepared_revision"),
    ("serving from the second again when the first cannot be recreated",
     "        _, lost = take_over(site, SECOND, insist=True)\n",
     "        lost = 'left where it was'\n",
     "test_promote_that_cannot_recreate_the_first_serves_from_the_second_again"),
    ("never promoting a rehearsal",
     "    require(not was.get('rehearsal'), 'A rehearsal is not promoted; go back and discard it.')\n",
     "",
     "test_a_rehearsal_tries_the_way_with_the_version_that_runs_and_is_never_promoted"),
    ("never removing a second container that runs",
     "    require(not any(running(inspect(name)) for name in names), 'The second container runs; go back first.')\n",
     "",
     "test_discard_removes_a_second_container_that_does_not_run_and_never_one_that_does"),
    ("looking only at volumes named for the second project",
     "    for name in sorted(n for n in listed(site, 'volume') if n.startswith(PROJECT + '_')):\n        if stray(site, name):\n",
     "    for name in sorted(listed(site, 'volume')):\n        if stray(site, name):\n",
     "test_discard_removes_only_empty_unused_volumes_of_the_second_project"),
    ("removing only volumes labelled as the second project's",
     "(described.get('Labels') or {}).get('com.docker.compose.project') == PROJECT and not users",
     "True and not users",
     "test_discard_removes_only_empty_unused_volumes_of_the_second_project"),
    ("removing only volumes no container mounts",
     " == PROJECT and not users\n",
     " == PROJECT\n",
     "test_discard_removes_only_empty_unused_volumes_of_the_second_project"),
    ("removing only empty volumes",
     "            and not any(Path(described['Mountpoint']).iterdir()))\n",
     "            )\n",
     "test_discard_removes_only_empty_unused_volumes_of_the_second_project"),
    ("keeping credentials out of what is refused",
     "'The second container is not set up as the first: ' + ', '.join(found['fields'] + found['critical']))",
     "'The second container is not set up as the first: ' + str(environment(second)))",
     "test_prepare_refuses_another_bot_or_database_by_name_without_the_value"),
]


def passes(test, tool=None):
    """Whether the test passes; one that does not end in a minute does not."""
    env = dict(os.environ)
    env.pop("GOUER_SWITCH_TOOL", None)
    if tool is not None:
        env["GOUER_SWITCH_TOOL"] = str(tool)
    try:
        return subprocess.run([sys.executable, "-m", "unittest", TESTS + test], cwd=ROOT, env=env,
                              capture_output=True, text=True, timeout=60).returncode == 0
    except subprocess.TimeoutExpired:
        return False


class SwitchSafeguardsAreTested(unittest.TestCase):
    def test_every_safeguard_taken_out_makes_its_test_fail(self):
        script = TOOL.read_text()
        work = Path(tempfile.mkdtemp(prefix="gouer-switch-meta-"))
        as_it_is = {}
        try:
            for index, (what, old, new, test) in enumerate(SAFEGUARDS):
                with self.subTest(what):
                    self.assertEqual(script.count(old), 1, "the safeguard is not written as this check expects")
                    copy = work / ("without-%02d.py" % index)
                    copy.write_text(script.replace(old, new))
                    compile(copy.read_text(), copy.name, "exec")
                    if test not in as_it_is:
                        as_it_is[test] = passes(test)
                    self.assertTrue(as_it_is[test], "the test does not pass on the script as it is")
                    self.assertFalse(passes(test, copy), "nothing noticed the script without " + what)
        finally:
            shutil.rmtree(work)


if __name__ == "__main__":
    unittest.main()
