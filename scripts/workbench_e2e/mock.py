"""只应答隔离测试的三种协议。Git 确认只向钩子传 JSON，不运行命令。"""
import sys,json,pathlib,time,os,uuid,re,subprocess
root=pathlib.Path(os.environ["DECKLINE_DATA_DIR"])
sys.stderr=open(root/('err%d'%os.getpid()),'a',encoding='utf8')
agent=sys.argv[1]
case=os.environ['LAB_CASE']
def send(**v):
    print(json.dumps(v),flush=True)
def log(s):
    # Windows 的追加模式不能保证多个进程的写入位置互不覆盖。
    with (root/f'calls-{os.getpid()}.txt').open('a',encoding='utf8') as f: print(agent,s,file=f)
def waitfile(s):
    for i in range(1200):
        if (root/s).exists() or (root/'exit').exists():return
        time.sleep(.05)
    raise TimeoutError(s)
def answer(text,sid):
    if '请汇总以上回复' in text:
        log('REPORT '+sid+' '+text[:400].replace('\n',' '))
        return 'SUMMARY-OK'
    if agent=='agy' and 'DECKLINE_DISPATCH ' in text:
        token=re.search('DECKLINE_DISPATCH ([A-Za-z0-9-]+)',text)[1]
        log('OWNER '+sid)
        mode={'partial':'parallel Claude,Codex','parallel':'parallel Claude,Codex','chain':'chain Claude,Codex','deny':'chain Claude,Codex','coldcodex':'one Codex','coldgemini':'one Gemini'}.get(case,'one Claude')
        return f'DECKLINE_DISPATCH {token} {mode}\nLAB-ORDER'
    log('WORK '+sid+' '+text[:140].replace('\n',' '))
    if case in ('git','deny') and agent=='claude':
        hook=subprocess.Popen([os.environ['LAB_HOST'],'--claude-hook'],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
        log('HOOK '+str(hook.pid))
        data=dict(session_id=sid,permission_mode='bypassPermissions',tool_name='Bash',tool_input=dict(command='git push --dry-run'),hook_event_name='PreToolUse')
        out=hook.communicate(json.dumps(data).encode())[0]
        assert b'deny' in out,out
        log('denied')
    waitfile(agent)
    log('DONE '+sid)
    return 'RESULT-'+('gemini' if agent=='agy' else agent)
log('launch')
if agent=='agy':
    if 'acp' not in sys.argv:sys.exit()
    base=pathlib.Path(sys.argv[sys.argv.index('--add-dir')+1])/'.agents'
    pre=next(iter(json.loads((base/'hooks.json').read_text(encoding='utf8')).values()))['PreInvocation'][0]['command']
    assert subprocess.check_output(pre,input=b'{"hookEventName":"PreInvocation"}',cwd=base).strip()==b'{}'
    config={'mode':'default'}
    for line in sys.stdin:
        q=json.loads(line)
        m=q['method']
        p=q.get('params',{})
        log(m)
        r={}
        if m=='initialize':r={'agentCapabilities':{'promptCapabilities':{'image':True}}}
        if m in ('session/new','session/resume','session/set_config_option'):
            if m=='session/set_config_option':config[p['configId']]=p['value']
            sid=p.get('sessionId',str(uuid.uuid4()))
            r=dict(sessionId=sid,configOptions=[dict(id=k,currentValue=v) for k,v in config.items()])
        if m=='session/prompt':
            a=answer(p['prompt'][0]['text'],sid)
            send(jsonrpc='2.0',method='session/update',params=dict(sessionId=sid,update=dict(sessionUpdate='agent_message_chunk',content=dict(type='text',text=a))))
            r=dict(stopReason='end_turn')
        send(jsonrpc='2.0',id=q['id'],result=r)
elif agent=='claude':
    sid=os.environ.get('DECKLINE_CLAUDE_ID','')
    for line in sys.stdin:
        q=json.loads(line)
        log(str(q)[:100])
        if q.get('type')!='user':continue
        send(type='system',subtype='init',session_id=sid,permissionMode='bypassPermissions',tools=['Read','Glob','Grep','Write','Edit','Bash','WebFetch','WebSearch','Agent'])
        a=answer(q['message']['content'],sid)
        send(type='result',subtype='success',is_error=False,result=a,stop_reason='end_turn')
else:
    for line in sys.stdin:
        cmd=json.loads(line)
        m=cmd.get('method','')
        if 'id' not in cmd:continue
        p=cmd.get('params') or {}
        log(m or str(cmd)[:250])
        r={}
        if m=='thread/start':
            r=dict(thread=dict(id=str(uuid.uuid4()),cwd=p['cwd'],ephemeral=p['ephemeral'],status=dict(type='idle')),model='local',approvalPolicy=p['approvalPolicy'],approvalsReviewer='user',sandbox=dict(type='dangerFullAccess' if p['sandbox']=='danger-full-access' else 'readOnly',networkAccess=False))
        if m=='turn/start':
            if case=='delay':waitfile('running')
            turn=str(uuid.uuid4())
            r={'turn':{'id':turn}}
        send(id=cmd['id'],result=r)
        if m=='turn/start':
            t=p['threadId']
            def event(method,**v):send(method=method,params=dict(threadId=t,turnId=turn,**v))
            log('RUNNING '+str([i.get('type') for i in p['input']]))
            text=p['input'][0].get('text','')
            if case=='stress':
                op=dict(type='commandExecution',id='build',command='lab',status='inProgress')
                event('item/started',item=op)
                for i in range(6000):
                    event('item/commandExecution/outputDelta',itemId='build',delta=f'LAB-{i:04} '+'x'*1800+'\n')
                    if i%100==0:
                        log('increment '+str(i))
                        time.sleep(.045)
                op.update(status='completed',exitCode=0)
                event('item/completed',item=op)
                event('turn/diff/updated',diff='diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,18000 @@\n'+('+LONG'+('P'*120)+'\n')*18000+'+TAIL\n')
                log('PATCH')
            if case=='queue':
                q=json.loads(next(sys.stdin))
                log('STEER '+str(q)[:380])
                assert q['method']=='turn/steer'
                send(id=q['id'],result=dict(turnId=turn))
            if case=='ask':
                patch=dict(id='a',type='fileChange',status='inProgress',changes=[dict(path='a.txt',kind=dict(type='add'),diff='+LAB')])
                event('item/started',item=patch)
                def ask(i,m,**args):
                    send(id=i,method='item/'+m,params=dict(threadId=t,turnId=turn,itemId='a' if i==71 else 'b',**args))
                    log('ASK '+str(i))
                    reply=json.loads(next(sys.stdin))
                    log('REPLY '+str(reply))
                    assert reply['id']==i
                ask(71,'fileChange/requestApproval')
                patch.update(status='completed')
                event('item/completed',item=patch)
                ask(72,'tool/requestUserInput',questions=[dict(id='q1',question='color?',options=[dict(label='BLUE')]),dict(id='q2',question='size?',options=[dict(label='BIG')])])
            a=answer(text,t)
            event('item/agentMessage/delta',itemId='output',delta=a)
            event('item/completed',item=dict(id='output',type='agentMessage',phase='final_answer',text=a))
            send(method='turn/completed',params=dict(threadId=t,turn={'id':turn,'status':'completed'}))
