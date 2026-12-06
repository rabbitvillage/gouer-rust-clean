#!/usr/bin/env python3
"""Trial switch (試跑切換, 10-13): a new version runs in a second application
container beside the one that runs now. Both use the one database, and only
one of them runs at a time. Going over and coming back are each "stop one, see
the bot lease given up, start the other": nothing is built, recreated or
edited on the way back, and the first container is the very one that ran
before. A second container that does not get ready is left by itself.

Placed as <root>/bin/remote-switch-<revision>.py, like the upgrade script;
steps in the deployment notes, 「試跑切換」. The new image is staged
and built by remote-upgrade.py (stage, launch) as for any upgrade.

  status           what runs now; reads only
  prepare REV      create the second container from the built image; it is not started
  switch REV       back up, stop the first, start the second
  back REV         stop the second, start the first again
  promote REV      the new version becomes the regular one: the first container
                   is recreated from it and the second removed
  discard REV      remove a second container that is not running
  rehearse         prepare with the version that runs now, to try the way
                   over and back alone (then switch, back and discard it)

Only for a version that adds no migration: the first container must be able
to take the database back as it left it.
"""
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time
import urllib.request
from urllib.error import HTTPError, URLError

# The host this switch is allowed on. Hosts with other services beside it keep
# to the plain upgrade; a root that is not listed is refused rather than guessed.
HOSTS = ('/opt/gouer',)
FIRST = 'gouer-rust-app-1'
SECOND = 'gouer-rust-next-app-1'
DB = 'gouer-rust-db-1'
PROJECT = 'gouer-rust-next'
SOCKET = ('gouer-rust_pgsocket', '/run/postgresql', True)
# Merged over the release's compose.yaml for the second container alone: the
# same `app` service under its own project name, on the database's own socket
# volume. Kept here, so a release packaged before this script can be tried too.
OVERRIDE = '''volumes:
  pgsocket:
    external: true
    name: gouer-rust_pgsocket
'''
# The service gives its loops 50 seconds to stop before it gives the lease
# up (SIGNAL_GRACE), so it is not killed before that.
STOP_SECONDS = 60
# A lease that was not given up runs out 90 seconds after its last renewal.
LEASE_SECONDS = 100
# As long as the upgrade script waits for the readiness endpoint.
READY_SECONDS = 90
HEALTHY_SECONDS = 60
# What must be the same bot on the same database, whatever else was set since.
CRITICAL = ('BOT_TOKEN', 'DATABASE_URL', 'ENCRYPTION_KEY', 'GOUER_MODE', 'HEALTH_BIND', 'TELEGRAM_API_BASE')
SAME = {
    'Config': ('User', 'Healthcheck'),
    'HostConfig': ('NetworkMode', 'ReadonlyRootfs', 'CapAdd', 'CapDrop', 'SecurityOpt', 'PidsLimit', 'Memory',
                   'NanoCpus', 'RestartPolicy', 'Init', 'Tmpfs', 'LogConfig', 'Privileged', 'PidMode',
                   'UsernsMode', 'ShmSize'),
}
PRIVATE = ('app.env', 'postgres.env', 'deployment.env')


class Refused(Exception):
    """Nothing was changed: what was found is not what this step starts from."""


def require(condition, message):
    if not condition:
        raise Refused(message)


class Site:
    def __init__(self, root, revision=None):
        self.root = root
        self.config = root / 'config'
        self.compose = root / 'bin/docker-compose-v5.5.1'
        self.logs = root / 'logs'
        self.revision = revision or self.deployed()
        require(re.fullmatch('[a-f0-9]{40}', self.revision), 'A full revision is required.')
        self.release = root / 'releases' / self.revision
        self.image = 'gouer-rust:' + self.revision
        self.next_env = self.config / 'deployment.next.env'

    def deployed(self):
        found = re.search(r'^GOUER_IMAGE=gouer-rust:([a-f0-9]{40})$', (self.config / 'deployment.env').read_text(), re.M)
        require(found, 'The deployed image is not named in deployment.env.')
        return found.group(1)

    def path(self, phase, suffix):
        stamp = datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ') + '-' + str(time.time_ns())[-6:]
        return self.logs / ('sw-' + self.revision + '-' + phase + '-' + stamp + suffix)

    def note(self, phase, value):
        path = self.path(phase, '.json')
        with path.open('x', encoding='utf-8') as out:
            json.dump(value, out, indent=2)
            out.write('\n')
        return path

    def run(self, args, timeout=180, stdout=subprocess.PIPE, env=None):
        result = subprocess.run([str(a) for a in args], stdout=stdout, stderr=subprocess.PIPE, timeout=timeout, env=env)
        if result.returncode:
            path = self.path('error', '.log')
            with path.open('xb') as out:
                out.write(result.stderr)
            raise RuntimeError('Command failed; private diagnostics retained: ' + path.name)
        return result.stdout if stdout == subprocess.PIPE else b''

    def keep_log(self, name, phase):
        """The container's output so far, kept privately before it is stopped."""
        with self.path(phase, '.log').open('xb') as out:
            subprocess.run(['docker', 'logs', '--timestamps', name], stdout=out, stderr=subprocess.STDOUT, timeout=120)


def tick(seconds=1):
    time.sleep(seconds)


def clock():
    return time.monotonic()


# ---- what Docker says

def inspect(name):
    """The container as Docker describes it, or None when there is none."""
    result = subprocess.run(['docker', 'inspect', '--type', 'container', name], stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=60)
    if result.returncode:
        return None
    return json.loads(result.stdout)[0]


def running(container):
    return bool(container and container['State'].get('Running'))


def health(container):
    return ((container or {}).get('State', {}).get('Health') or {}).get('Status')


def environment(container):
    return dict(item.split('=', 1) for item in container['Config'].get('Env') or [])


def mounts(container):
    """(source, target, read-only) of every mount, however Docker wrote it."""
    found = set()
    for bind in container['HostConfig'].get('Binds') or []:
        source, target, *options = bind.split(':')
        found.add((source, target, 'ro' in ','.join(options).split(',')))
    for mount in container['HostConfig'].get('Mounts') or []:
        found.add((mount.get('Source'), mount.get('Target'), bool(mount.get('ReadOnly'))))
    return found


def differences(first, second):
    """Where the second container is not set up as the first; names only,
    never a value. `fields` and `critical` must be empty for it to be used;
    the rest is what app.env or the release's compose.yaml changed since the
    first one was created, for the person to read."""
    fields = [part + '.' + key for part, keys in SAME.items() for key in keys
              if first[part].get(key) != second[part].get(key)]
    if mounts(first) != mounts(second) or SOCKET not in mounts(second):
        fields.append('Mounts')
    one, two = environment(first), environment(second)
    return {
        'fields': fields,
        'critical': sorted(key for key in CRITICAL if key not in one or one.get(key) != two.get(key)),
        'env_added': sorted(set(two) - set(one)),
        'env_removed': sorted(set(one) - set(two)),
        'env_changed': sorted(key for key in set(one) & set(two) if one[key] != two[key] and key not in CRITICAL),
    }


def sql(site, query):
    # The secret is expanded only inside the database container.
    command = 'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -tA -v ON_ERROR_STOP=1 -c ' + shlex.quote(query)
    return site.run(['docker', 'exec', '--user', 'postgres', DB, 'sh', '-c', command]).decode().strip()


def leases(site):
    """Bot leases still held (the main bot's and its clones')."""
    return int(sql(site, "SELECT count(*) FROM leases WHERE name LIKE 'telegram:%' AND expires_at > extract(epoch FROM now())::bigint"))


def versions(site):
    return int(sql(site, 'SELECT count(*) FROM schema_versions'))


def ready():
    """The readiness endpoint's answer when the service is ready, else None."""
    url = os.environ.get('GOUER_HEALTH_URL', 'http://127.0.0.1:18787/readyz')
    require(re.fullmatch(r'http://127\.0\.0\.1:[0-9]{1,5}/readyz', url), 'The health address must be host-local.')
    try:
        with urllib.request.urlopen(url, timeout=5) as response:
            body = json.load(response)
    except (HTTPError, URLError, OSError, ValueError):
        return None
    good = body.get('ready') is True and body.get('polling') is True and body.get('database') is True
    return body if good and body.get('mode') == 'polling' else None


def hashes(site):
    return {name: hashlib.sha256((site.config / name).read_bytes()).hexdigest() for name in PRIVATE}


def validate(site):
    result = json.loads(site.run(['python3', site.release / 'deploy/validate.py', '--mode', 'polling', '--config-dir', site.config]))
    require(result['mode'] == 'polling', 'The service is not in polling mode.')


def backup(site):
    manifest = json.loads(site.run(['python3', site.release / 'deploy/backup.py', '--compose-bin', site.compose,
                                    '--config-dir', site.config, '--output-dir', site.root / 'backups'], timeout=660))
    require(manifest['archive_verified'] and manifest['bytes'] > 0, 'The backup was not verified.')
    return manifest


def listed(site, kind):
    return set(site.run(['docker', kind, 'ls', '--format', '{{.Name}}']).decode().split())


def project_containers(site):
    out = site.run(['docker', 'ps', '--all', '--filter', 'label=com.docker.compose.project=' + PROJECT, '--format', '{{.Names}}'])
    return sorted(out.decode().split())


# ---- the steps that stop and start

def stop(site, name):
    site.run(['docker', 'stop', '-t', str(STOP_SECONDS), name], timeout=STOP_SECONDS + 60)
    require(not running(inspect(name)), name + ' did not stop.')


def start(site, name):
    site.run(['docker', 'start', name], timeout=60)


def leases_given_up(site):
    """Seconds until no bot lease is held; the old process gives it up as it
    stops, and one that was killed first leaves it to run out."""
    began = clock()
    while leases(site):
        require(clock() - began < LEASE_SECONDS, 'A bot lease is still held.')
        tick()
    return round(clock() - began, 1)


def serves(site, name, seen=None):
    """Wait for `name`, just started, to serve: its process stays up, the
    readiness endpoint answers ready, then Docker's own probe turns healthy
    and a bot lease is held. Why it does not, or None. `seen` is told when
    the endpoint first answered."""
    restarts = (inspect(name) or {}).get('RestartCount', 0)
    began, answered = clock(), False
    while True:
        container = inspect(name)
        if not running(container) or container.get('RestartCount', 0) != restarts:
            return 'it stopped or was restarted'
        if not answered:
            if ready():
                began, answered = clock(), True
                if seen is not None:
                    seen['ready'] = began
            elif clock() - began > READY_SECONDS:
                return 'not ready in time'
        else:
            state = health(container)
            if state == 'healthy':
                return None if leases(site) else 'it holds no bot lease'
            if state == 'unhealthy' or clock() - began > HEALTHY_SECONDS:
                return 'not healthy in time'
        tick()


def take_over(site, taking, insist=False, seen=None):
    """Start `taking` once no bot lease is held. `insist`: the container that
    ran before is started even when a lease is still held; it takes the bot
    as soon as it can. Why it does not serve (None when it does)."""
    waited = None
    try:
        waited = leases_given_up(site)
    except (RuntimeError, Refused) as error:
        if not insist:
            return waited, str(error)
    try:
        start(site, taking)
        if seen is not None:
            seen['started'] = clock()
        return waited, serves(site, taking, seen)
    except (RuntimeError, Refused) as error:
        return waited, str(error)


def hand_over(site, leaving, taking, insist=False):
    """Stop one container, start the other: how long the bot was away, and
    why the other does not serve (None when it does). Nothing is raised once
    the one that leaves is stopped, so the caller can always go back."""
    began, seen = clock(), {}
    stop(site, leaving)
    waited, problem = take_over(site, taking, insist, seen)
    return gap(began, seen, waited), problem


def gap(began, seen, waited):
    """How long the bot was away. It polls again within a tenth of a second
    of its container starting (10-13, on the host), so `until_started` is the
    time it was away; `until_ready` is when the readiness endpoint said so,
    which waits for a poll to return: up to 25 seconds more in a quiet hour.
    `settled`: until it was also seen healthy, or given up on."""
    def since(mark):
        return round(seen[mark] - began, 1) if mark in seen else None
    return {'seconds_until_started': since('started'), 'seconds_until_ready': since('ready'),
            'settled_seconds': round(clock() - began, 1), 'lease_wait_seconds': waited}


def unchanged(site, was):
    """Whether what a step must leave alone was left alone."""
    now, then = hashes(site), was['hashes']
    return {'database_container': (inspect(DB) or {}).get('Id') == was['database_id'],
            'app_and_database_settings': all(now[name] == then[name] for name in ('app.env', 'postgres.env'))}


# ---- phases

def status(site):
    first, second = inspect(FIRST), inspect(SECOND)
    serving = 'first' if running(first) else 'second' if running(second) else 'none'

    def describe(container):
        if container is None:
            return None
        return {'image': container['Config']['Image'], 'running': running(container), 'health': health(container),
                'restarts': container.get('RestartCount', 0), 'started': container['State'].get('StartedAt')}
    return {'serving': serving, 'ready': bool(ready()), 'first': describe(first), 'second': describe(second),
            'deployment_image': 'gouer-rust:' + site.deployed(), 'leases_held': leases(site),
            'schema_version': versions(site), 'database': health(inspect(DB))}


def fit_for_trial(site):
    """What every step towards the new version starts from."""
    marker = site.release / 'REVISION'
    require(marker.is_file() and marker.read_text().strip() == site.revision, 'This revision is not staged here.')
    label = site.run(['docker', 'image', 'inspect', '--format', '{{index .Config.Labels "org.opencontainers.image.revision"}}', site.image])
    require(label.decode().strip() == site.revision, 'The image was not built from this revision.')
    wanted = len(list((site.release / 'migrations').glob('*.sql')))
    require(wanted == versions(site), 'This version changes the schema; use the plain upgrade.')
    validate(site)


def prepare(site, rehearsal=False):
    fit_for_trial(site)
    first, database = inspect(FIRST), inspect(DB)
    require(running(first) and health(first) == 'healthy' and ready(), 'The first container is not serving.')
    require(health(database) == 'healthy', 'The database is not healthy.')
    require(rehearsal or first['Config']['Image'] != site.image, 'This version already runs; nothing to try.')
    require(not rehearsal or first['Config']['Image'] == site.image, 'A rehearsal uses the version that runs.')
    require(inspect(SECOND) is None and not project_containers(site) and not site.next_env.exists(),
            'A second container or its settings exist; see status, then back or discard.')
    before = {'hashes': hashes(site), 'volumes': listed(site, 'volume'), 'networks': listed(site, 'network')}
    require(SOCKET[0] in before['volumes'], 'The database socket volume was not found.')
    fd = os.open(site.next_env, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'w') as out:
        out.write('GOUER_CONFIG_DIR=' + str(site.config) + '\nGOUER_IMAGE=' + site.image + '\n')
    override = site.logs / ('sw-' + site.revision + '-compose.next.yaml')
    override.write_text(OVERRIDE)
    # As compose.sh does: explicit files, project name and local socket, and
    # nothing ambient. Created only; this script starts it with plain Docker,
    # so nothing else of this project can come up with it.
    env = {key: value for key, value in os.environ.items()
           if key not in ('DOCKER_CONTEXT', 'DOCKER_TLS_VERIFY', 'DOCKER_CERT_PATH', 'DOCKER_TLS', 'GOUER_IMAGE',
                          'GOUER_CONFIG_DIR', 'COMPOSE_ENV_FILES', 'COMPOSE_FILE', 'COMPOSE_PROFILES',
                          'COMPOSE_PROJECT_NAME')}
    env |= {'DOCKER_HOST': 'unix:///var/run/docker.sock', 'COMPOSE_DISABLE_ENV_FILE': 'true'}
    try:
        with site.path('create', '.log').open('xb') as out:
            site.run([site.compose, '--project-name', PROJECT, '--env-file', site.next_env,
                      '--file', site.release / 'deploy/compose.yaml', '--file', override,
                      'up', '--no-start', '--no-deps', '--no-build', 'app'], timeout=240, stdout=out, env=env)
        second = inspect(SECOND)
        require(second is not None and not running(second), 'The second container was not created as expected.')
        require(project_containers(site) == [SECOND], 'The second project holds more than the application.')
        require(second['Config']['Image'] == site.image, 'The second container has another image.')
        found = differences(first, second)
        require(not found['fields'] and not found['critical'],
                'The second container is not set up as the first: ' + ', '.join(found['fields'] + found['critical']))
        now = inspect(FIRST)
        require(now['Id'] == first['Id'] and running(now) and inspect(DB)['Id'] == database['Id'],
                'The running containers changed.')
        require(hashes(site) == before['hashes'], 'The private settings changed.')
    except Exception:
        # Nothing of a second container that cannot be used is left behind;
        # what went wrong is what gets reported, not the clearing up.
        try:
            discard(site, quiet=True)
        except (RuntimeError, Refused):
            pass
        raise
    result = {'prepared': site.revision, 'first': FIRST, 'first_id': first['Id'], 'first_image': first['Config']['Image'],
              'second': SECOND, 'second_id': second['Id'], 'database_id': database['Id'], 'hashes': before['hashes'],
              'env_added': found['env_added'], 'env_removed': found['env_removed'], 'env_changed': found['env_changed'],
              'new_volumes': sorted(listed(site, 'volume') - before['volumes']),
              'new_networks': sorted(listed(site, 'network') - before['networks']), 'rehearsal': rehearsal}
    site.note('prepared', result)
    return result


def prepared(site):
    notes = sorted(site.logs.glob('sw-' + site.revision + '-prepared-*.json'))
    require(notes, 'Prepare this revision first.')
    return json.loads(notes[-1].read_text())


def switch(site):
    was = prepared(site)
    fit_for_trial(site)
    first, second, database = inspect(FIRST), inspect(SECOND), inspect(DB)
    require(first and first['Id'] == was['first_id'] and running(first) and health(first) == 'healthy' and ready(),
            'The first container is not the one prepared for, or is not serving.')
    require(second and second['Id'] == was['second_id'] and not running(second), 'The second container is not as prepared.')
    require(database and database['Id'] == was['database_id'] and health(database) == 'healthy', 'The database changed.')
    require(hashes(site) == was['hashes'], 'The private settings changed since prepare; discard and prepare again.')
    found = differences(first, second)
    require(not found['fields'] and not found['critical'], 'The second container is not set up as the first.')
    saved = backup(site)
    site.keep_log(FIRST, 'first')
    over, problem = hand_over(site, FIRST, SECOND)
    if problem:
        # Left by itself: the first container is as it was, start it again.
        site.keep_log(SECOND, 'second')
        home, lost = hand_over(site, SECOND, FIRST, insist=True)
        result = {'switched': False, 'why': problem, 'came_back': lost is None, 'first_problem': lost,
                  'serving': FIRST if lost is None else 'none', 'seconds_trying_new': over['settled_seconds'],
                  'seconds_back_until_started': home['seconds_until_started'],
                  'seconds_back_until_ready': home['seconds_until_ready'], 'backup': saved['file']}
        site.note('came-back', result)
        return result
    result = {'switched': site.revision, 'serving': SECOND, 'kept': FIRST,
              'seconds_until_started': over['seconds_until_started'], 'seconds_until_ready': over['seconds_until_ready'],
              'lease_wait_seconds': over['lease_wait_seconds'], 'backup': saved['file'], 'unchanged': unchanged(site, was)}
    site.note('switched', result)
    return result


def back(site):
    was = prepared(site)
    first, second = inspect(FIRST), inspect(SECOND)
    require(first and first['Id'] == was['first_id'], 'The first container is not the one that ran before.')
    require(second is not None, 'There is no second container.')
    require(not running(first), 'The first container already runs.')
    if running(second):
        site.keep_log(SECOND, 'second')
        home, problem = hand_over(site, SECOND, FIRST, insist=True)
    else:
        began, seen = clock(), {}
        waited, problem = take_over(site, FIRST, insist=True, seen=seen)
        home = gap(began, seen, waited)
    result = {'back': problem is None, 'serving': FIRST if problem is None else 'none', 'why': problem,
              'seconds_until_started': home['seconds_until_started'], 'seconds_until_ready': home['seconds_until_ready'],
              'lease_wait_seconds': home['lease_wait_seconds'], 'unchanged': unchanged(site, was)}
    site.note('back', result)
    return result


def promote(site):
    was = prepared(site)
    require(not was.get('rehearsal'), 'A rehearsal is not promoted; go back and discard it.')
    first, second = inspect(FIRST), inspect(SECOND)
    require(second and second['Id'] == was['second_id'] and running(second) and health(second) == 'healthy' and ready(),
            'The second container is not serving.')
    require(first and first['Id'] == was['first_id'] and not running(first), 'The first container is not as it was left.')
    fit_for_trial(site)
    current = (site.config / 'deployment.env').read_text()
    expected = 'GOUER_IMAGE=' + first['Config']['Image']
    require(current.splitlines().count(expected) == 1, 'deployment.env does not name the first container\'s image.')
    saved = backup(site)
    kept = site.path('deployment-before', '.env')
    with kept.open('x') as out:
        out.write(current)
    site.keep_log(SECOND, 'second')
    began, seen = clock(), {}
    stop(site, SECOND)
    try:
        leases_given_up(site)
        temporary = site.config / ('deployment.env.next-' + site.revision)
        with temporary.open('x') as out:
            out.write(current.replace(expected, 'GOUER_IMAGE=' + site.image))
            out.flush()
            os.fsync(out.fileno())
        os.replace(temporary, site.config / 'deployment.env')
        validate(site)
        # The plain upgrade's own step: only the application is recreated.
        with site.path('compose', '.log').open('xb') as out:
            site.run(['bash', site.release / 'deploy/compose.sh', '--mode', 'polling', site.compose, site.config,
                      'up', '--detach', '--no-deps', '--no-build', '--wait', '--wait-timeout', '180', 'app'],
                     timeout=240, stdout=out)
        problem = serves(site, FIRST, seen)
        if not problem and inspect(FIRST)['Config']['Image'] != site.image:
            problem = 'the first container has another image'
    except (RuntimeError, Refused, OSError) as error:
        problem = str(error)
    if problem:
        # The second container still exists: serve from it again, and leave
        # what is half done for a person to look at.
        if running(inspect(FIRST)):
            site.run(['docker', 'stop', '-t', str(STOP_SECONDS), FIRST], timeout=STOP_SECONDS + 60)
        _, lost = take_over(site, SECOND, insist=True)
        result = {'promoted': False, 'why': problem, 'serving': SECOND if lost is None else 'none', 'second_problem': lost,
                  'deployment_env_names': 'gouer-rust:' + site.deployed(), 'deployment_before': kept.name}
        site.note('promote-failed', result)
        return result
    away = round(clock() - began, 1)
    kept_as_was = unchanged(site, was)
    discard(site, quiet=True)
    after = backup(site)
    result = {'promoted': site.revision, 'serving': FIRST, 'seconds_until_healthy': away, 'before_backup': saved['file'],
              'after_backup': after['file'], 'deployment_before': kept.name, 'schema_version': versions(site),
              'unchanged': kept_as_was}
    site.note('promoted', result)
    return result


def stray(site, name):
    """Whether `name` is a volume Compose made for the second project that
    nothing ever used: labelled as that project's, mounted by no container,
    and empty. (10-13, on the host: creating the second container also makes
    the project's own, unused `pgdata`.)"""
    described = json.loads(site.run(['docker', 'volume', 'inspect', name]))[0]
    users = site.run(['docker', 'ps', '--all', '--filter', 'volume=' + name, '--format', '{{.Names}}']).decode().split()
    return ((described.get('Labels') or {}).get('com.docker.compose.project') == PROJECT and not users
            and not any(Path(described['Mountpoint']).iterdir()))


def discard(site, quiet=False):
    """Remove the second container, its settings and the empty volumes Compose
    made beside it; never a container that runs."""
    names = sorted(set(project_containers(site)) | ({SECOND} if inspect(SECOND) else set()))
    require(not any(running(inspect(name)) for name in names), 'The second container runs; go back first.')
    removed = []
    for name in names:
        site.run(['docker', 'rm', name], timeout=60)
        removed.append(name)
    if site.next_env.exists():
        site.next_env.unlink()
        removed.append(site.next_env.name)
    # Only names of the second project are looked at; the database's own
    # volumes are of the first.
    for name in sorted(n for n in listed(site, 'volume') if n.startswith(PROJECT + '_')):
        if stray(site, name):
            site.run(['docker', 'volume', 'rm', name], timeout=60)
            removed.append(name)
    result = {'discarded': removed, 'left_volumes': sorted(n for n in listed(site, 'volume') if n.startswith(PROJECT + '_')),
              'left_networks': sorted(n for n in listed(site, 'network') if n.startswith(PROJECT + '_'))}
    if not quiet:
        site.note('discarded', result)
    return result


def outcome(result):
    """0 done; 2 the new version does not serve and the other one does again;
    3 nothing serves, a person is needed; 4 done, but something that had to
    stay as it was did not."""
    if result.get('switched') is False or result.get('promoted') is False or result.get('back') is False:
        return 2 if result.get('serving') in (FIRST, SECOND) else 3
    return 0 if all(result.get('unchanged', {}).values()) else 4


def main(arguments):
    root = Path(__file__).resolve().parent.parent
    if str(root) not in HOSTS:
        print('Unknown deployment root; list this host in HOSTS first', file=sys.stderr)
        return 1
    os.umask(0o077)
    os.environ['DOCKER_HOST'] = 'unix:///var/run/docker.sock'
    for name in ('DOCKER_CONTEXT', 'DOCKER_TLS_VERIFY', 'DOCKER_CERT_PATH', 'DOCKER_TLS'):
        os.environ.pop(name, None)
    phases = {'prepare': prepare, 'switch': switch, 'back': back, 'promote': promote, 'discard': discard}
    try:
        if arguments == ['status']:
            result = status(Site(root))
        elif arguments == ['rehearse']:
            result = prepare(Site(root), rehearsal=True)
        elif len(arguments) == 2 and arguments[0] in phases:
            result = phases[arguments[0]](Site(root, arguments[1]))
        else:
            print(__doc__, file=sys.stderr)
            return 1
    except Refused as refusal:
        print(json.dumps({'refused': str(refusal)}))
        return 1
    except RuntimeError as failure:
        # A command failed where nothing catches it: say what serves now.
        result = {'failed': str(failure)}
        try:
            result['now'] = status(Site(root))
        except (RuntimeError, Refused, OSError):
            result['now'] = None
        print(json.dumps(result))
        return 1 if (result['now'] or {}).get('ready') else 3
    print(json.dumps(result))
    return outcome(result)


if __name__ == '__main__':
    raise SystemExit(main(sys.argv[1:]))
