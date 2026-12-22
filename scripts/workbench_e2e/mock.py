"""只应答隔离测试的三种协议。Git 确认使用测试目录里的替身程序，不接真实仓库。"""
import sys,json,pathlib,time,os,uuid,re,subprocess
root=pathlib.Path(os.environ["DECKLINE_DATA_DIR"])
sys.stderr=open(root/('err%d'%os.getpid()),'a',encoding='utf8')
agent=sys.argv[1]
case=os.environ['LAB_CASE']
# 这些场景要重开程序或切到 CLI，Codex 会话留一份本地记录。
KEPT=('terminal','tour','tourcli','toursmall','split','teamchain','teampair')
adjust=case.startswith(('restrict','withdraw'))
def send(**v):
    print(json.dumps(v),flush=True)
def log(s):
    # Windows 的追加模式不能保证多个进程的写入位置互不覆盖。
    with (root/f'calls-{os.getpid()}.txt').open('a',encoding='utf8') as f: print(agent,s,file=f)
def record(path,role,body):
    with path.open('a',encoding='utf8') as stream:
        stream.write(json.dumps(dict(type='response_item',payload=dict(type='message',role=role,content=[dict(type='input_text' if role=='user' else 'output_text',text=body)])))+'\n')
def claude_file(sid):
    folder=re.sub('[^a-zA-Z0-9]','-',str(pathlib.Path.cwd()))
    return root/'.claude'/'projects'/folder/(sid+'.jsonl')
def cli(save):
    """交互式 CLI 的替身：一直开着，收到问题就写进会话记录。"""
    assert sys.stdin.isatty() and sys.stdout.isatty()
    (root/'cli-pid').write_text(str(os.getpid()))
    log('CLI-READY')
    print('CLI session connected')
    while True:
        question=input('> ')
        assert question in ('SESSION-ROUNDTRIP','SLOW'),repr(question)
        save(question)
        log('CLI-SAVED')
def claude_cli(sid):
    """会登记自己忙不忙、能用 /clear 换会话的 Claude 替身。"""
    begin,seat=int(time.time()*1000),root/'.claude'/'sessions'
    seat.mkdir(exist_ok=True)
    def tell(status):
        # 整份换掉，工作台不会读到写了一半的。
        part=seat/'part'
        part.write_text(json.dumps(dict(pid=os.getpid(),sessionId=sid,status=status,startedAt=begin)),encoding='utf8')
        part.replace(seat/f'{os.getpid()}.json')
    tell('idle')
    log('CLI-READY '+sid)
    print('CLI session connected')
    while True:
        question=input('> ')
        if question=='/clear':
            sid=str(uuid.uuid4())
            tell('idle')
            print('cleared')
            log('CLI-CLEARED '+sid)
            continue
        tell('busy')
        for role,text in [('user',question),('assistant','ANSWER-'+question)]:
            if role=='assistant' and question=='SLOW':wait_slow()
            with claude_file(sid).open('a',encoding='utf8') as f:
                f.write(json.dumps(dict(sessionId=sid,cwd=str(pathlib.Path.cwd()),type=role,message=dict(content=text,stop_reason='end_turn')))+'\n')
        tell('idle')
        log('CLI-SAVED '+question)
def raw_cli():
    """认整段粘贴的 CLI 替身：收到什么按键都原样记进 cli-input.txt，不回答。"""
    import ctypes
    k=ctypes.windll.kernel32
    k.GetStdHandle.restype=ctypes.c_void_p
    keys,out=ctypes.c_void_p(k.GetStdHandle(-10)),ctypes.c_void_p(k.GetStdHandle(-11))
    assert k.SetConsoleMode(keys,0x200) and k.SetConsoleMode(out,7)
    sys.stdout.write('\x1b[?2004h\x1b[1mCLI session connected\x1b[0m\r\n> ')
    sys.stdout.flush()
    log('CLI-READY')
    buf,n=ctypes.create_unicode_buffer(4096),ctypes.c_ulong()
    while k.ReadConsoleW(keys,buf,4095,ctypes.byref(n),None):
        got=buf[:n.value]
        with (root/'cli-input.txt').open('a',encoding='utf8',newline='') as f:f.write(got)
        sys.stdout.write(re.sub('\x1b\\[20[01]~','',got).replace('\r\n','\n').replace('\r','\n').replace('\n','\r\n'))
        sys.stdout.flush()
def wait_slow():
    log('CLI-SLOW')
    while not (root/'slow-done').exists():time.sleep(.05)
def alone():
    """聊天写会话时，CLI 必须已经退出。"""
    if not case.startswith('terminal') or not (root/'cli-pid').exists():return
    import ctypes
    k=ctypes.windll.kernel32
    h=k.OpenProcess(0x1000,False,int((root/'cli-pid').read_text()))
    code=ctypes.c_ulong()
    assert not h or k.GetExitCodeProcess(h,ctypes.byref(code)) and code.value!=259,'CLI 还开着'
    log('CLI-GONE')
if case=='terminalclear' and agent=='claude' and '--resume' in sys.argv and '-p' not in sys.argv:
    sid=sys.argv[sys.argv.index('--resume')+1]
    assert claude_file(sid).is_file()
    claude_cli(sid)
if case=='terminalclaude' and agent=='claude' and '--resume' in sys.argv and '-p' not in sys.argv:
    sid=sys.argv[sys.argv.index('--resume')+1]
    path=claude_file(sid)
    assert path.is_file()
    def save(question):
        for role,text in [('user',question),('assistant','TERMINAL-ANSWER')]:
            if role=='assistant' and question=='SLOW':wait_slow()
            with path.open('a',encoding='utf8') as f:
                f.write(json.dumps(dict(sessionId=sid,cwd=str(pathlib.Path.cwd()),type=role,message=dict(content=text,stop_reason='end_turn')))+'\n')
    cli(save)
if case=='terminalagy' and agent=='agy' and '--conversation' in sys.argv:
    sid=sys.argv[sys.argv.index('--conversation')+1]
    assert (root/sid).is_file()
    # 真的 AGY 开始和结束一轮都会触发钩子，工作台靠它知道忙不忙、答完没有。
    base=next(f for f in (pathlib.Path(sys.argv[i+1])/'.agents' for i,v in enumerate(sys.argv) if v=='--add-dir') if (f/'hooks.json').exists())
    hooks=next(iter(json.loads((base/'hooks.json').read_text(encoding='utf8')).values()))
    def tell(event,question):
        body=json.dumps(dict(hookEventName=event,conversationId=sid,rootConversationId=sid,lastUserInput=question)).encode()
        assert subprocess.check_output(hooks[event][0]['command'],input=body,cwd=base).strip()==b'{}'
    def save(question):
        tell('PreInvocation',question)
        (root/sid).write_text(question)
        tell('Stop',question)
    cli(save)
if case in KEPT and 'resume' in sys.argv:
    path=root/(sys.argv[-1]+'.jsonl')
    assert path.is_file()
    if case.startswith(('tour','split')):raw_cli()
    def save(question):
        event=lambda kind:path.open('a',encoding='utf8').write(json.dumps(dict(type='event_msg',payload=dict(type=kind)),separators=(',',':'))+'\n')
        event('task_started')
        record(path,'user',question)
        if question=='SLOW':wait_slow()
        record(path,'assistant','TERMINAL-ANSWER')
        event('task_complete')
    cli(save)
COMMANDS=[('doctor','[prompt-audit]','Health-check the setup'),('compact','<optional instructions>','Free up context'),('context','','Show context usage'),
    ('goal','','Keep working until done'),('code-review','[target]','Review the diff'),('clear','','Start over'),('lab-skill','<topic>','A skill installed by the user')]
def control(q):
    """客户端自己的指令表、型号和额度。"""
    kind=q['request']['subtype']
    reply={'get_usage':dict(rate_limits_available=True,rate_limits=dict(five_hour=dict(utilization=33))),
        'initialize':dict(commands=[dict(name=n,argumentHint=h,description=d) for n,h,d in COMMANDS],
            models=[dict(value='opus',displayName='Opus 5.6',supportedEffortLevels=['low','medium','high','xhigh','max'])])}.get(kind,{})
    # 工作台一收到回复就会结束这个进程，先记再回。
    log('CONTROL '+kind)
    send(type='control_response',response=dict(request_id=q['request_id'],subtype='success',response=reply))
if '--version' in sys.argv:
    print({'claude':'2.1.355 (Claude Code)','codex':'codex-cli 0.179.0','agy':'1.6.1'}[agent])
    sys.exit()
if agent=='agy' and sys.argv[2:]==['usage','--json']:
    send(command=dict(data=dict(groups=[dict(buckets=[dict(id='gemini-5h',remaining_fraction=.78,reset_time='2027-01-12T05:00:00Z')])])))
    sys.exit()
def waitfile(s):
    for i in range(1200):
        if (root/s).exists() or (root/'exit').exists():return
        time.sleep(.05)
    raise TimeoutError(s)
def answer(text,sid):
    if text.startswith('/'):
        # 自带指令必须原样送到，后面不带任何工作台的说明。
        log('NATIVE '+repr(text))
        return '已执行 '+text
    if '请汇总以上回复' in text:
        log('REPORT '+sid+' '+text[:400].replace('\n',' '))
        return 'SUMMARY-OK'
    if (agent=='agy' or case.startswith('team') and agent=='claude') and 'LAB-ORDER' in text and 'DECKLINE_DISPATCH ' in text:
        token=re.search('DECKLINE_DISPATCH ([A-Za-z0-9-]+)',text)[1]
        log('OWNER '+sid)
        mode={'partial':'parallel Claude,Codex','parallel':'parallel Claude,Codex','chain':'chain Claude,Codex','teamchain':'chain Gemini,Codex','teampair':'parallel Gemini,Codex','deny':'chain Codex,Claude','git':'one Codex','coldcodex':'one Codex','coldgemini':'one Gemini'}.get(case,'one Claude')
        return f'DECKLINE_DISPATCH {token} {mode}\nLAB-ORDER'
    alone()
    log('WORK '+sid+' '+text[:140].replace('\n',' '))
    if case in ('git','deny') and agent=='codex':
        # 询问模式的 Codex 经过工作台代理，转发目标是隔离目录的测试程序，不接真实 Git。
        proxy=pathlib.Path(os.environ['PATH'].split(';')[0])/'git.exe'
        assert proxy.is_relative_to(root/'Deckline/Workbench/Commands')
        assert pathlib.Path(os.environ['DECKLINE_REAL_GIT'])==root/'git.exe'
        hook=subprocess.Popen([proxy,'push','--dry-run'],env=dict(os.environ,CODEX_THREAD_ID=sid),
                              stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        log('HOOK '+str(hook.pid))
        _,error=hook.communicate(timeout=25)
        assert hook.returncode==126 and b'Deckline' in error,error
        log('denied')
    waitfile(agent)
    log('DONE '+sid)
    if agent=='codex' and adjust and 'LAB-ADJUST' in text:
        token=re.search('DECKLINE_DISPATCH ([A-Za-z0-9-]+)',text)[1]
        return f'DECKLINE_DISPATCH {token} one Gemini\n核对配置'
    return 'RESULT-'+('gemini' if agent=='agy' else agent)
if agent=='git':
    log('unexpected git' if 'push' in sys.argv else 'git status probe')
    sys.exit(77)
if agent!='claude':log('launch')
if agent=='agy':
    if 'models' in sys.argv:
        log('models')
        if case=='restartagy':waitfile('config-ready')
        print('gemini-4-neon\tGemini Local',flush=True)
        log('catalog-ready')
        sys.exit()
    if 'acp' not in sys.argv:sys.exit()
    folders=[pathlib.Path(sys.argv[i+1])/'.agents' for i,v in enumerate(sys.argv) if v=='--add-dir']
    log('FOLDERS '+str(['skills' if (f/'skills.json').exists() else 'hooks' for f in folders]))
    base=next((f for f in folders if (f/'hooks.json').exists()),None)
    if base:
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
        if case=='terminalagy' and m=='session/load':
            question=(root/p['sessionId']).read_text()
            pairs=[('BEFORE-CLI','RESULT-gemini')]
            if question:pairs.append((question,'TERMINAL-ANSWER'))
            for user,assistant in pairs:
                for role,text in [('user',user),('agent',assistant)]:
                    send(jsonrpc='2.0',method='session/update',params=dict(sessionId=p['sessionId'],update=dict(sessionUpdate=role+'_message_chunk',content=dict(type='text',text=text))))
        if m=='session/prompt':
            if case=='terminalagy':(root/sid).touch()
            a=answer(p['prompt'][0]['text'],sid)
            send(jsonrpc='2.0',method='session/update',params=dict(sessionId=sid,update=dict(sessionUpdate='agent_message_chunk',content=dict(type='text',text=a))))
            r=dict(stopReason='end_turn')
        send(jsonrpc='2.0',id=q['id'],result=r)
        if m=='session/new':
            send(jsonrpc='2.0',method='session/update',params=dict(sessionId=sid,update=dict(sessionUpdate='available_commands_update',
                availableCommands=[dict(name=n,description=d,input=dict(hint=h)) for n,h,d in COMMANDS])))
elif agent=='claude':
    sid=next((sys.argv[i+1] for i,v in enumerate(sys.argv) if v in ('--session-id','--resume')),'')
    for line in sys.stdin:
        q=json.loads(line)
        if q.get('type')=='control_request':
            control(q)
            continue
        log(str(q)[:100])
        if q.get('type')!='user':continue
        if case in ('terminalclaude','terminalclear'):
            path=claude_file(sid)
            path.parent.mkdir(parents=True,exist_ok=True)
            path.touch()
        send(type='system',subtype='init',session_id=sid,permissionMode='bypassPermissions',tools=['Read','Glob','Grep','Write','Edit','Bash','WebFetch','WebSearch','Agent'])
        a=answer(q['message']['content'],sid)
        send(type='result',subtype='success',is_error=False,result=a,stop_reason='end_turn')
else:
    def inspect(cmd):
        m=cmd.get('method','')
        if m=='config/read':r=dict(config=dict(model='local',model_reasoning_effort='medium'))
        elif m=='model/list':r=dict(data=[dict(model='local',defaultReasoningEffort='medium',supportedReasoningEfforts=[dict(reasoningEffort='medium')])])
        elif m=='account/rateLimits/read':r={}
        else:return False
        log(m)
        if case=='quota' and m=='account/rateLimits/read':return True
        if case=='restart' and m=='config/read':waitfile('config-ready')
        if case=='restarthalf' and not (root/'config-ready').exists():
            if m=='config/read':r=dict(config=dict(model='local'))
            if m=='model/list':r=dict(data=[])
        send(id=cmd['id'],result=r)
        return True
    def incoming():
        for line in sys.stdin:
            cmd=json.loads(line)
            if not inspect(cmd):return cmd
        raise EOFError()
    for line in sys.stdin:
        cmd=json.loads(line)
        m=cmd.get('method','')
        if 'id' not in cmd:continue
        p=cmd.get('params') or {}
        if inspect(cmd):continue
        log(m or str(cmd)[:250])
        r={}
        if m=='thread/start' or m=='thread/resume' and case in KEPT:
            r=dict(thread=dict(id=p.get('threadId') or str(uuid.uuid4()),cwd=p.get('cwd') or str(pathlib.Path.cwd()),ephemeral=p.get('ephemeral',False),status=dict(type='idle')),model=p.get('model','local'),reasoningEffort='medium',approvalPolicy=p['approvalPolicy'],approvalsReviewer='user',sandbox=dict(type='dangerFullAccess' if p['sandbox']=='danger-full-access' else 'readOnly',networkAccess=False))
            if case in KEPT:
                sid=r['thread']['id']
                path=root/(sid+'.jsonl')
                r['thread'].update(path=str(path),originator='deckline_workbench')
            if case in KEPT and m=='thread/start':
                path.write_text(json.dumps(dict(type='session_meta',payload=dict(id=sid,cwd=p['cwd'],originator='deckline_workbench')))+'\n',encoding='utf8')
                record(path,'user','BEFORE-CLI')
                record(path,'assistant','RESULT-codex')
        if m=='turn/start':
            if case=='delay':waitfile('running')
            turn=str(uuid.uuid4())
            r={'turn':{'id':turn}}
        if m in ('thread/compact/start','review/start'):
            turn=str(uuid.uuid4())
            if m=='review/start':r={'turn':{'id':turn}}
            send(id=cmd['id'],result=r)
            t=p['threadId']
            send(method='turn/started',params=dict(threadId=t,turn=dict(id=turn)))
            log('NATIVE '+m)
            time.sleep(.2)
            if m=='review/start':
                send(method='item/agentMessage/delta',params=dict(threadId=t,turnId=turn,itemId='raw',delta='{"findings":[]}'))
                send(method='item/completed',params=dict(threadId=t,turnId=turn,item=dict(id='final',type='agentMessage',phase='final_answer',text='没有发现问题。')))
            send(method='turn/completed',params=dict(threadId=t,turn=dict(id=turn,status='completed')))
            continue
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
            if case=='queue' or adjust and 'LAB-ADJUST' in text:
                q=incoming()
                log('STEER '+str(q)[:380])
                assert q['method']=='turn/steer'
                if adjust:assert '〔文件 · example.txt〕' in str(q)
                if adjust and case.endswith('late'):
                    waitfile('codex')
                    send(id=q['id'],error=dict(code=-32001,message="Steer not accepted"))
                else:send(id=q['id'],result=dict(turnId=turn))
            if case=='ask':
                patch=dict(id='a',type='fileChange',status='inProgress',changes=[dict(path='a.txt',kind=dict(type='add'),diff='+LAB')])
                event('item/started',item=patch)
                def ask(i,m,**args):
                    send(id=i,method='item/'+m,params=dict(threadId=t,turnId=turn,itemId='a' if i==71 else 'b',**args))
                    log('ASK '+str(i))
                    reply=incoming()
                    log('REPLY '+str(reply))
                    assert reply['id']==i
                ask(71,'fileChange/requestApproval')
                patch.update(status='completed')
                event('item/completed',item=patch)
                ask(72,'tool/requestUserInput',questions=[dict(id='q1',question='color?',options=[dict(label='BLUE')]),dict(id='q2',question='size?',options=[dict(label='BIG')])])
            streamed=''
            if case=='scroll':
                for wave in range(5):
                    if wave:waitfile('wave'+str(wave))
                    for i in range(220 if not wave else 35):
                        part=f'第 {wave:02}-{i:03} 行    阅读位置测试    0123456789    让每行的文字不同\n'
                        streamed+=part
                        event('item/agentMessage/delta',itemId='output',delta=part)
                        if wave:time.sleep(.012)
                    if wave==4:
                        for part in ['\n| **项目** | 结果 | 说明 |\r\n','|:-|-:', '|:-:|\r\n','|| 通过 | 空单元格 |\r\n','| 路径 | 通过 | 中文路径和空格完整保留 |\r\n']:
                            streamed+=part
                            event('item/agentMessage/delta',itemId='output',delta=part)
                            time.sleep(.04)
                    log('WAVE '+str(wave))
            a=answer(text,t)
            event('item/agentMessage/delta',itemId='output',delta=a)
            event('item/completed',item=dict(id='output',type='agentMessage',phase='final_answer',text=streamed+a))
            send(method='turn/completed',params=dict(threadId=t,turn={'id':turn,'status':'completed'}))
