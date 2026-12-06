#!/usr/bin/env python3
"""Scoped polling upgrade; retain configuration, database and unrelated containers."""
# Template (09-27): copy to remote-nf-<revision>.py for each release. When the
# schema changes, edit the two version/table checks (stage: before the upgrade,
# upgrade: after it).
# tests/deployment/test_upgrade_schema.py checks both against migrations/.
# One script for every host (10-02): it finds its deployment from where it is
# placed (<root>/bin/) and takes what the host must keep from HOSTS below.
# Only the app container is recreated: the database container stays as it
# was created, and this script never recreates it (it was, on purpose, on
# 10-01: no memory or CPU limit since, as deploy/compose.yaml has it).
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import stat
import subprocess
import sys
import tarfile
import time
import urllib.request
from urllib.error import HTTPError

ROOT=Path(__file__).resolve().parent.parent
# What an upgrade leaves as it found it on each host, besides this project's
# own database container and private settings: the neighbouring containers
# (example host A: other services run beside it) and the kernel's IPv4
# forwarding where it is off on purpose (host A; Docker's default, on, is left
# unchecked on host B, which runs this project alone). A deployment root that
# is not listed is refused rather than guessed. Edit this table for your hosts.
HOSTS={
    '/srv/gouer':{'neighbours':('neighbour-app-1','neighbour-app-2'),'forwarding':'0'},
    '/opt/gouer':{'neighbours':(),'forwarding':None},
}
assert str(ROOT) in HOSTS,'Unknown deployment root; list this host in HOSTS first'
HOST=HOSTS[str(ROOT)]
PHASE=sys.argv[1]
if PHASE=='check':
    # Read-only, for the revision that runs now: no archive, nothing staged.
    REV=re.search(r'^GOUER_IMAGE=gouer-rust:([a-f0-9]{40})$',(ROOT/'config'/'deployment.env').read_text(),re.M).group(1);DIGEST='0'*64
else:REV,DIGEST=sys.argv[2:4]
assert re.fullmatch('[a-f0-9]{40}',REV) and re.fullmatch('[a-f0-9]{64}',DIGEST)
RELEASE=ROOT/'releases'/REV
PREFIX=ROOT/'logs'/('nf-'+REV)
COMPOSE=ROOT/'bin/docker-compose-v5.5.1'
CONFIG=ROOT/'config'
APP='gouer-rust-app-1'
DB='gouer-rust-db-1'
os.umask(0o077)
os.environ['DOCKER_HOST']='unix:///var/run/docker.sock'
for name in ('DOCKER_CONTEXT','DOCKER_TLS_VERIFY','DOCKER_CERT_PATH','DOCKER_TLS'):
    os.environ.pop(name,None)

def run(args,timeout=180):
    result=subprocess.run(args,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=timeout)
    if result.returncode:
        path=Path(str(PREFIX)+'-'+PHASE+'-error-'+str(time.time_ns())+'.log')
        with path.open('xb') as out:out.write(result.stderr)
        raise RuntimeError('Command failed; private diagnostics retained')
    return result.stdout

def write_json(suffix,value):
    path=Path(str(PREFIX)+'-'+suffix+'.json')
    with path.open('x',encoding='utf-8') as out:json.dump(value,out,indent=2);out.write('\n')
    return path

def container(name):
    template='{"id":{{json .Id}},"image":{{json .Config.Image}},"image_id":{{json .Image}},"started":{{json .State.StartedAt}},"restarts":{{.RestartCount}},"status":{{json .State.Status}},"health":{{json .State.Health.Status}},"network":{{json .HostConfig.NetworkMode}},"readonly":{{json .HostConfig.ReadonlyRootfs}},"user":{{json .Config.User}},"memory":{{.HostConfig.Memory}},"cpus":{{.HostConfig.NanoCpus}},"caps":{{json .HostConfig.CapDrop}},"security":{{json .HostConfig.SecurityOpt}}}'
    return json.loads(run(['docker','inspect','--format',template,name]))

def sql(query):
    # Secret expansion occurs only inside the existing database container.
    command='export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -tA -v ON_ERROR_STOP=1 -c '+shlex.quote(query)
    return run(['docker','exec','--user','postgres',DB,'sh','-c',command]).decode().strip()

def fingerprint(only=None):
    tables=sql("SELECT tablename FROM pg_tables WHERE schemaname='public' ORDER BY tablename").splitlines()
    result={}
    for table in tables:
        assert re.fullmatch('[a-z_]+',table)
        if only is not None and table not in only:continue
        row=sql('SELECT count(*)::text || \':\' || md5(coalesce(string_agg(md5(row_to_json(t)::text),\'\' ORDER BY md5(row_to_json(t)::text)),\'\')) FROM "'+table+'" t')
        count,digest=row.split(':');result[table]={'count':int(count),'digest':digest}
    return result

# The business tables an upgrade must leave as they were.
PROTECTED=('points','point_entries','member_actions','point_adjustments')

def settings_content():
    return sql("SELECT md5(coalesce(string_agg(tenant||':'||chat_id||':'||module||':'||body::jsonb::text,',' ORDER BY tenant,chat_id,module),'')) FROM settings")

def business():
    return {'tables':fingerprint(PROTECTED),'settings_content':settings_content()}

def endpoint(route):
    try:
        with urllib.request.urlopen('http://127.0.0.1:18787/'+route,timeout=5) as response:
            return {'status':response.status,'body':json.load(response)}
    except HTTPError as response:
        return {'status':response.code,'body':json.load(response)}

def inventory():
    result={'app':container(APP),'db':container(DB),'neighbours':{name:container(name) for name in HOST['neighbours']},'health':endpoint('healthz'),'ready':endpoint('readyz'),'forwarding':Path('/proc/sys/net/ipv4/ip_forward').read_text().strip(),'private_hashes':{name:hashlib.sha256((CONFIG/name).read_bytes()).hexdigest() for name in ('app.env','postgres.env')},'settings_content':settings_content(),'tables':fingerprint(),'versions':[int(n) for n in sql('SELECT version FROM schema_versions ORDER BY version').splitlines()]}
    assert result['health']['status']==200 and result['ready']['status']==200
    assert result['ready']['body']['database'] is True and result['ready']['body']['polling'] is True and result['ready']['body']['ready'] is True
    assert result['ready']['body']['mode']=='polling' and HOST['forwarding'] in (None,result['forwarding'])
    assert all(c['status']=='running' and c['health']=='healthy' for c in [result['app'],result['db'],*result['neighbours'].values()])
    assert sql("SELECT rolsuper FROM pg_roles WHERE rolname='gouer'")=='f'
    return result

def backup():
    manifest=json.loads(run(['python3',str(RELEASE/'deploy/backup.py'),'--compose-bin',str(COMPOSE),'--config-dir',str(CONFIG),'--output-dir',str(ROOT/'backups')],timeout=660))
    assert manifest['archive_verified'] and manifest['bytes']>0
    return manifest

def validate():
    return json.loads(run(['python3',str(RELEASE/'deploy/validate.py'),'--mode','polling','--config-dir',str(CONFIG)]))

if PHASE=='stage':
    assert ROOT.is_dir() and stat.S_IMODE(ROOT.stat().st_mode)==0o700
    archive=ROOT/'uploads'/('gouer-'+REV+'.tar')
    assert hashlib.sha256(archive.read_bytes()).hexdigest()==DIGEST
    # A previous stage attempt may have extracted already; verify instead of re-extracting.
    if RELEASE.is_dir() and (RELEASE/'REVISION').read_text().strip()==REV:
        source=None
    else:
        RELEASE.mkdir(mode=0o700)
        source=tarfile.open(archive)
    if source is not None:
      with source:
          seen=set()
          for item in source:
              name=PurePosixPath(item.name)
              assert not name.is_absolute() and '..' not in name.parts and item.name not in seen
              seen.add(item.name)
              target=RELEASE.joinpath(*name.parts)
              if item.isdir():target.mkdir(mode=0o700,parents=True,exist_ok=True)
              else:
                  assert item.isfile()
                  target.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
                  with source.extractfile(item) as inp,target.open('xb') as out:out.write(inp.read())
                  target.chmod(0o755 if item.mode&0o111 else 0o644)
    assert (RELEASE/'REVISION').read_text().strip()==REV
    assert validate()['mode']=='polling'
    before=inventory();write_json('before',before)
    # From the running 0772966 (1.1 補十八～補二十; the schema is 1.1 補十七's:
    # 32 versions, 70 tables, schema_versions included).
    # 10-03: the production host runs e527eae (1.1 補二十四: 33 versions, 71
    # tables); an older host still at 0772966 needs (32, 70) here.
    # 10-05: the production host runs 8304fa4 (1.1 補二十八: 34 versions, 72
    # tables); 1.1 補三十 adds none, so before and after are the same.
    # 10-19: 1.1 補四十七 adds 0035 bot_activations (啟用人紀錄): the host
    # still runs 34 versions, 72 tables before; 35 and 73 after.
    # 10-19: the production host runs 7468d93 (35 versions, 73 tables).
    # 10-20: 1.1 補五十三 (網頁後台) adds 0036 button_styles, dashboard_logins
    # and dashboard_sessions: the host still runs 35 versions, 73 tables
    # before; 36 and 76 after.
    # 10-20: the production host runs 70cf428 (36 versions, 76 tables).
    # 10-20: 1.1 補五十四 (網頁後台常用功能) adds 0037 dashboard_shortcuts: the
    # host runs 36 versions, 76 tables before; 37 and 77 after.
    # 10-20: the production host runs 39c7280 (37 versions, 77 tables).
    # 10-27: 1.1 補六十 (底圖庫自訂圖) adds 0038 card_gallery: the host runs 37
    # versions, 77 tables before; 38 and 78 after.
    # 10-28: 1.1 補六十一 (刪除已編輯訊息) and 補六十二 (刷屏相簿算一則) add
    # 0039, two columns of message_history (no table): 補六十 and 補六十一 going up together, the
    # host runs 37 versions, 77 tables before; 39 and 78 after. Were 補六十
    # deployed first, this line reads 38 (range(1,39)) and 78 for 補六十一.
    # 10-28: the production host runs 910ed0f (補六十～六十二: 39 versions, 78 tables).
    # 11-11: the production host runs a5627ae (補六十五: 40 versions, 79
    # tables); 1.1 補六十六 adds no migration, so 40 and 79 after as well.
    assert before['versions']==list(range(1,41)) and len(before['tables'])==79
    print(json.dumps({'staged':REV,'root':str(ROOT),'archive_sha256':DIGEST,'old_image':before['app']['image'],'tables_before':len(before['tables']),'neighbours_healthy':sorted(before['neighbours'])}))
elif PHASE=='check':
    # What stage would find on this host now; writes nothing.
    assert validate()['mode']=='polling'
    now=inventory()
    print(json.dumps({'checked':str(ROOT),'image':now['app']['image'],'app':now['app']['health'],'db':now['db']['health'],'app_restarts':now['app']['restarts'],'neighbours_healthy':sorted(now['neighbours']),'forwarding':now['forwarding'],'forwarding_expected':HOST['forwarding'],'schema_version':len(now['versions']),'tables':len(now['tables']),'ready':now['ready']['status']}))
elif PHASE=='launch':
    assert not Path(str(PREFIX)+'-build.json').exists()
    output=Path(str(PREFIX)+'-launcher.log').open('xb')
    child=subprocess.Popen(['python3',str(Path(__file__).resolve()),'build',REV,DIGEST],stdin=subprocess.DEVNULL,stdout=output,stderr=subprocess.STDOUT,start_new_session=True)
    write_json('launch',{'pid':child.pid,'revision':REV,'at':time.time()})
    print(json.dumps({'build_pid':child.pid,'revision':REV}))
elif PHASE=='build':
    started=time.time()
    log=ROOT/'logs'/('nf-build-'+REV+'.log')
    with log.open('xb') as output:
        result=subprocess.run(['bash',str(RELEASE/'deploy/build.sh')],cwd=RELEASE,stdout=output,stderr=subprocess.STDOUT)
    state={'pid':os.getpid(),'revision':REV,'exit_code':result.returncode,'started':started,'finished':time.time(),'log':str(log)}
    if result.returncode==0:
        state['image_id']=run(['docker','image','inspect','--format','{{.Id}}','gouer-rust:'+REV]).decode().strip()
        assert run(['docker','image','inspect','--format','{{index .Config.Labels "org.opencontainers.image.revision"}}','gouer-rust:'+REV]).decode().strip()==REV
    write_json('build',state)
    print(json.dumps(state))
elif PHASE=='status':
    state=Path(str(PREFIX)+'-build.json')
    if state.exists():print(state.read_text())
    else:
        launch=json.loads(Path(str(PREFIX)+'-launch.json').read_text())
        proc=Path('/proc')/str(launch['pid'])/'cmdline'
        alive=proc.exists() and (Path(__file__).name.encode() in proc.read_bytes())
        log=ROOT/'logs'/('nf-build-'+REV+'.log')
        print(json.dumps({'running':alive,'pid':launch['pid'],'revision':REV,'log_bytes':log.stat().st_size if log.exists() else 0,'tail':log.read_text(errors='replace')[-1800:] if log.exists() else ''}))
elif PHASE=='upgrade':
    built=json.loads(Path(str(PREFIX)+'-build.json').read_text());assert built['exit_code']==0
    before=json.loads(Path(str(PREFIX)+'-before.json').read_text())
    fresh=inventory()
    assert fresh['app']['id']==before['app']['id'] and fresh['db']==before['db'] and fresh['neighbours']==before['neighbours'] and fresh['private_hashes']==before['private_hashes']
    assert validate()['mode']=='polling'
    before=fresh;write_json('pre-upgrade',before)
    pre_backup=backup();write_json('backup-before',pre_backup)
    with Path(str(PREFIX)+'-app-before.log').open('xb') as out:
        result=subprocess.run(['docker','logs','--timestamps',APP],stdout=out,stderr=subprocess.STDOUT)
        assert result.returncode==0
    # Stop only this app, then let its 90-second lease expire naturally.
    # Keep the configuration unchanged until the old process has stopped.
    with Path(str(PREFIX)+'-stop.log').open('xb') as out:
        stopped=subprocess.run(['bash',str(RELEASE/'deploy/compose.sh'),'--mode','polling',str(COMPOSE),str(CONFIG),'stop','--timeout','40','app'],stdout=out,stderr=subprocess.STDOUT,timeout=80)
    assert stopped.returncode==0
    assert json.loads(run(['docker','inspect','--format','{{json .State.Running}}',APP])) is False
    write_json('stopped',{'at':time.time(),'natural_lease_wait_seconds':95})
    print(json.dumps({'app_stopped':True,'natural_lease_wait_seconds':95}),flush=True)
    time.sleep(95)
    current=(CONFIG/'deployment.env').read_text()
    expected='GOUER_IMAGE='+before['app']['image']
    assert current.splitlines().count(expected)==1
    saved=Path(str(PREFIX)+'-deployment-before.env')
    with saved.open('x') as out:out.write(current)
    updated=current.replace(expected,'GOUER_IMAGE=gouer-rust:'+REV)
    temporary=CONFIG/('deployment.env.next-'+REV)
    with temporary.open('x') as out:out.write(updated);out.flush();os.fsync(out.fileno())
    os.replace(temporary,CONFIG/'deployment.env')
    assert validate()['mode']=='polling'
    # The business tables and the settings are compared around the new
    # version's migrations alone, the old app stopped and the new one not yet
    # serving (09-30: compared after it served, the points earned by messages
    # queued while it was down stopped an upgrade that had gone well).
    quiet=business()
    with Path(str(PREFIX)+'-migrate.log').open('xb') as out:
        result=subprocess.run(['bash',str(RELEASE/'deploy/compose.sh'),'--mode','polling',str(COMPOSE),str(CONFIG),'run','-T','--rm','--no-deps','app','migrate'],stdout=out,stderr=subprocess.STDOUT,timeout=240)
        assert result.returncode==0,'Migration did not complete; see private log'
    migrated=business()
    assert migrated['settings_content']==quiet['settings_content'],'Settings content changed'
    for name in PROTECTED:assert migrated['tables'][name]==quiet['tables'][name],name
    write_json('migrated',{'protected':list(PROTECTED),'unchanged':True})
    deploy_log=Path(str(PREFIX)+'-compose.log')
    with deploy_log.open('xb') as out:
        result=subprocess.run(['bash',str(RELEASE/'deploy/compose.sh'),'--mode','polling',str(COMPOSE),str(CONFIG),'up','--detach','--no-deps','--no-build','--wait','--wait-timeout','180','app'],stdout=out,stderr=subprocess.STDOUT,timeout=240)
        assert result.returncode==0,'Application upgrade did not complete; see private log'
    for _ in range(45):
        try:
            if endpoint('readyz')['status']==200:break
        except Exception:pass
        time.sleep(2)
    after=inventory()
    assert after['app']['image']=='gouer-rust:'+REV and after['app']['image_id']==built['image_id']
    assert after['db']==before['db'] and after['neighbours']==before['neighbours'] and after['private_hashes']==before['private_hashes']
    assert after['forwarding']==before['forwarding'],'IPv4 forwarding changed'
    # 32 versions, 70 tables (schema_versions included): 1.1 補十七 (10-02)
    # rebuilds ai_appeals keyed per group in 0032 (through ai_appeals_v2,
    # renamed back; no table more or fewer); 防洪排隊 (10-01) added
    # 0031 flood_queue, the inbox's lane and the jobs' priority columns; 1.1 補九 (09-30) added
    # 0030 ad_memory and ad_memory_exempt (本地記憶庫); 0029 operators (授權名單) came with 1.1; the
    # card tables (card_titles, now the 尊贵 list, card_group_assets, and the
    # older card ones) are kept as they were.
    # 1.1 補二十四 (10-03) adds 0033 verification_releases (手動解除紀錄): 33
    # versions, 71 tables.
    # 1.1 補二十八 (10-04) adds 0034 emoji_reaction_counts (表情回應每日計數): 34
    # versions, 72 tables.
    # 1.1 補四十七 (10-19) adds 0035 bot_activations (啟用人紀錄): 35 versions,
    # 73 tables.
    # 1.1 補五十三 (10-20) adds 0036 button_styles (逐顆按鈕顏色),
    # dashboard_logins and dashboard_sessions (網頁後台登入): 36 versions,
    # 76 tables.
    # 1.1 補五十四 (10-20) adds 0037 dashboard_shortcuts (網頁後台常用功能):
    # 37 versions, 77 tables.
    # 1.1 補六十 (10-27) adds 0038 card_gallery (底圖庫的自訂圖，所有群共用):
    # 38 versions, 78 tables.
    # 1.1 補六十一 and 補六十二 (10-28) add 0039, message_history's digest
    # (刪除已編輯訊息的內容指紋) and album (刷屏相簿算一則) columns: 39
    # versions, still 78 tables.
    # 1.1 補六十五 (11-04) adds 0040 private_contacts (私聊過的人，廣播的第三個
    # 對象): 40 versions, 79 tables.
    assert after['versions']==list(range(1,41)) and len(after['tables'])==79
    for key in ('network','readonly','user','caps','security'):assert after['app'][key]==before['app'][key],key
    # No memory or CPU limit since 09-28 (deploy/compose.yaml): 0 is unlimited.
    # Not compared with before, which still had them on the first such upgrade.
    assert after['app']['memory']==0 and after['app']['cpus']==0,'Application still has a memory or CPU limit'
    post_backup=backup();write_json('backup-after',post_backup)
    report={'revision':REV,'source_sha256':DIGEST,'image_id':built['image_id'],'before_image':before['app']['image'],'before_backup':pre_backup,'after_backup':post_backup,'verified':after,'protected_business_tables_preserved':True,'db_container_preserved':True,'neighbours_preserved':sorted(after['neighbours']),'credentials_preserved':True,'polling_enabled':True,'natural_lease_wait_seconds':95,'settings_content_preserved':True}
    path=write_json('verified',report)
    print(json.dumps({'upgraded':REV,'image_id':built['image_id'],'schema_version':40,'tables':79,'protected_business_tables_preserved':True,'db_container_preserved':True,'neighbours_preserved':sorted(after['neighbours']),'polling_enabled':True,'evidence':str(path)}))
else:raise ValueError('Unknown phase')
