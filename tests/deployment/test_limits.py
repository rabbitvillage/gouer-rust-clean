"""Container resource limits (09-28): neither container has a memory or CPU
limit (on every host); the process cap and the security settings stay; the
upgrade expects the new app container unlimited instead of comparing its
limits with the old one's."""
from pathlib import Path
import re
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"


def services(text):
    """The keys of each service in compose.yaml (two-space services, four-space keys)."""
    found, name, inside = {}, None, False
    for line in text.splitlines():
        if line == "services:":
            inside = True
            continue
        if inside and line and not line.startswith(" "):
            inside, name = False, None
        if not inside:
            continue
        service = re.fullmatch(r"  ([a-z_]+):", line)
        if service:
            name = service.group(1)
            found[name] = set()
        elif name:
            key = re.match(r"    ([a-z_]+):", line)
            if key:
                found[name].add(key.group(1))
    return found


class ResourceLimits(unittest.TestCase):
    def test_containers_have_no_memory_or_cpu_limit_but_keep_the_rest(self):
        found = services((DEPLOY / "compose.yaml").read_text())
        self.assertEqual(set(found), {"db", "app"})
        for name, keys in found.items():
            for limit in ("mem_limit", "memswap_limit", "mem_reservation", "cpus", "cpu_quota",
                          "cpu_shares", "cpuset", "deploy"):
                self.assertNotIn(limit, keys, name)
            for kept in ("pids_limit", "security_opt", "restart", "healthcheck", "logging"):
                self.assertIn(kept, keys, name)
        self.assertIn("shm_size", found["db"])
        for kept in ("read_only", "cap_drop", "user", "tmpfs", "init"):
            self.assertIn(kept, found["app"])

    def test_the_upgrade_expects_the_app_unlimited_instead_of_unchanged(self):
        script = (DEPLOY / "remote-upgrade.py").read_text()
        compile(script, "remote-upgrade.py", "exec")
        compared = re.search(
            r"for key in \(([^)]*)\):assert after\['app'\]\[key\]==before\['app'\]\[key\]", script)
        self.assertIsNotNone(compared)
        keys = {key.strip().strip("'") for key in compared.group(1).split(",")}
        # The first upgrade without limits starts from a container that had them.
        self.assertEqual(keys, {"network", "readonly", "user", "caps", "security"})
        self.assertIn("assert after['app']['memory']==0 and after['app']['cpus']==0", script)
        # Both are still read from docker inspect.
        self.assertIn('"memory":{{.HostConfig.Memory}}', script)
        self.assertIn('"cpus":{{.HostConfig.NanoCpus}}', script)
        # The database container is left as it is (never recreated here).
        self.assertIn("after['db']==before['db']", script)


if __name__ == "__main__":
    unittest.main()


class BuildLimits(unittest.TestCase):
    def test_the_image_build_sets_no_memory_or_cpu_limit(self):
        # 09-29: the release link outgrew the old 2 GiB build cap and was killed.
        script = (DEPLOY / "build.sh").read_text()
        for flag in ("--memory", "--memory-swap", "--cpu-period", "--cpu-quota", "--cpus", "--cpuset"):
            self.assertNotIn(flag, script)
        self.assertIn("docker build --network=host", script)
