"""只应答隔离测试的三种协议。Git 确认使用测试目录里的替身程序，不接真实仓库。"""
import sys,json,pathlib,time,os,uuid,re,subprocess,threading
root=pathlib.Path(os.environ["DECKLINE_DATA_DIR"])
sys.stderr=open(root/('err%d'%os.getpid()),'a',encoding='utf8')
agent=sys.argv[1]
case=os.environ['LAB_CASE']
# 这些场景要重开程序或切到 CLI，Codex 会话留一份本地记录。
KEPT=('terminal','tour','tourcli','toursmall','split','finder','projects','teamchain','teampair','teamtalk','teamcli','teammates')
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
    # 目录名里带着整条路径，容易超过 260 个字符。
    return pathlib.Path('\\\\?\\'+str(root/'.claude'/'projects'/folder/(sid+'.jsonl')))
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
def full_screen(k,keys,buf,n):
    """像 Claude Code 全屏那样自己管滚动：收鼠标滚轮，一格三行，不告诉终端滚到了哪。按 q 退出。"""
    import ctypes,shutil
    lines=[f'第 {i} 行' for i in range(200)];up=0
    sys.stdout.write('\x1b[?1049h\x1b[?1000h\x1b[?1006h')
    while True:
        rows=shutil.get_terminal_size().lines-2;end=len(lines)-up
        sys.stdout.write('\x1b[H'+'\r\n'.join(t+'\x1b[K' for t in lines[max(end-rows,0):end])+f'\r\n> \x1b[K');sys.stdout.flush()
        log(f'CLI-FULL {up}')
        if not k.ReadConsoleW(keys,buf,4095,ctypes.byref(n),None) or 'q' in buf[:n.value]:break
        got=buf[:n.value]
        up=min(max(up+3*(got.count('\x1b[<64;')-got.count('\x1b[<65;')),0),len(lines)-rows)
    sys.stdout.write('\x1b[?1006l\x1b[?1000l\x1b[?1049l');sys.stdout.flush()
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
    buf,n,tail=ctypes.create_unicode_buffer(4096),ctypes.c_ulong(),''
    while k.ReadConsoleW(keys,buf,4095,ctypes.byref(n),None):
        got=buf[:n.value]
        tail=(tail+got)[-4:]
        if tail=='FULL':full_screen(k,keys,buf,n);tail='';continue
        with (root/'cli-input.txt').open('a',encoding='utf8',newline='') as f:f.write(got)
        sys.stdout.write(re.sub('\x1b\\[20[01]~','',got).replace('\r\n','\n').replace('\r','\n').replace('\n','\r\n'))
        sys.stdout.flush()
def mate_cli(begin,finish):
    """替主对话干活的 CLI：下面画着输入框，认整段粘贴。按了回车才开工，等到放行的文件再答。连按两次 Ctrl+C 退出。"""
    import ctypes,shutil
    k=ctypes.windll.kernel32
    k.GetStdHandle.restype=ctypes.c_void_p
    keys,out=ctypes.c_void_p(k.GetStdHandle(-10)),ctypes.c_void_p(k.GetStdHandle(-11))
    assert k.SetConsoleMode(keys,0x200) and k.SetConsoleMode(out,7)
    typed,said='',[agent.upper()+' session connected']
    def draw():
        body=typed if len(typed)<200 else f'[Pasted text #1 +{typed.count(chr(10))} lines]'
        line='─'*(shutil.get_terminal_size().columns-1)
        sys.stdout.write('\x1b[H\x1b[2J'+'\r\n'.join([*said,'',line,'> '+body,line,'  lab'])+'\x1b[2A\r');sys.stdout.flush()
    sys.stdout.write('\x1b[?2004h');draw()
    log('CLI-READY')
    buf,n,rest,pasting,left=ctypes.create_unicode_buffer(4096),ctypes.c_ulong(),'',False,0
    while k.ReadConsoleW(keys,buf,4095,ctypes.byref(n),None):
        rest+=buf[:n.value]
        while rest:
            mark=next((m for m in ('\x1b[200~','\x1b[201~') if rest.startswith(m)),None)
            if mark:pasting=mark.endswith('200~');rest=rest[6:];continue
            if rest[0]=='\x1b' and len(rest)<6 and '\x1b[200~'.startswith(rest):break
            ch,rest=rest[0],rest[1:]
            if ch=='\x03' and not pasting:
                left+=1
                if left>1:sys.exit()
                typed='';continue
            left=0
            if ch=='\r' and not pasting:
                if not typed:continue
                question,typed=typed,'';log('CLI-TASK '+question[:140].replace('\n',' ').replace('\r',' '))
                said.append('● 开始查');draw();begin(question)
                if agent=='agy' and (root/'asks').exists():pass
                waitfile('mate-'+agent);text='RESULT-'+('gemini' if agent=='agy' else agent)
                said.append('● '+text);finish(question,text);log('CLI-DONE')
            elif ch=='\x15' and not pasting:typed=''
            else:typed+=ch
        draw()
def tools(config):
    """照真 CLI 的做法启动工作台给的小工具，握手后返回一个「调用并等结果」的函数。"""
    server=json.loads(config)['mcpServers']['deckline']
    p=subprocess.Popen([server['command'],*server['args']],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8',env={k:v for k,v in os.environ.items() if not k.startswith('DECKLINE_')})
    number=iter(range(1,99))
    def ask(method,params):
        n=next(number)
        p.stdin.write(json.dumps(dict(jsonrpc='2.0',id=n,method=method,params=params),ensure_ascii=False)+'\n');p.stdin.flush()
        while True:
            r=json.loads(p.stdout.readline())
            if r.get('id')==n:return r['result']
            log('CLI-PROGRESS '+r['params']['message'])
            sys.stdout.write('\r\x1b[2K  … '+r['params']['message']);sys.stdout.flush()
    log('CLI-GUIDE '+ask('initialize',dict(protocolVersion='2025-06-18',capabilities={},clientInfo=dict(name='lab',version='1')))['instructions'][:60].replace('\n',' '))
    assert [t['name'] for t in ask('tools/list',{})['tools']]==['ask','wait']
    return lambda name,**a:ask('tools/call',dict(name=name,arguments=a,_meta=dict(progressToken='p1')))
def lead_cli(sid):
    """团队里的队长：收到问题就用小工具叫队友，拿到答复再回答。"""
    begin,seat=int(time.time()*1000),root/'.claude'/'sessions'
    seat.mkdir(exist_ok=True)
    def tell(status):
        part=seat/'part'
        part.write_text(json.dumps(dict(pid=os.getpid(),sessionId=sid,status=status,startedAt=begin)),encoding='utf8')
        part.replace(seat/f'{os.getpid()}.json')
    def save(role,text):
        with claude_file(sid).open('a',encoding='utf8') as f:
            f.write(json.dumps(dict(sessionId=sid,cwd=str(pathlib.Path.cwd()),type=role,message=dict(content=text,stop_reason='end_turn')))+'\n')
    def nested():
        # 队长跑的命令里又开了一个 Claude，也登记了自己；这时主进程的登记文件正在改写，有一会儿读不到。
        time.sleep(1);sub=str(uuid.uuid4())
        claude_file(sub).write_text(json.dumps(dict(sessionId=sub,type='user',message=dict(content='NESTED')))+'\n',encoding='utf8')
        code='import json,os,sys,time\nf=os.path.join(sys.argv[1],str(os.getpid())+".json")\nopen(f,"w").write(json.dumps(dict(pid=os.getpid(),sessionId=sys.argv[2],status="busy",startedAt=int(time.time()*1000))))\ntime.sleep(3)\nos.remove(f)'
        subprocess.Popen([sys.executable,'-c',code,str(seat),sub]);time.sleep(.8)
        f=seat/f'{os.getpid()}.json';f.rename(seat/'away');time.sleep(.8);(seat/'away').rename(f);log('NESTED')
    told=sys.argv[sys.argv.index('--append-system-prompt')+1] if '--append-system-prompt' in sys.argv else ''
    call=tools(sys.argv[sys.argv.index('--mcp-config')+1]) if told else None
    tell('idle')
    log('CLI-READY '+('LEAD ' if any(lead in told and tool in told for lead,tool in (('你是这条会话的队长','ask 工具'),('You lead this chat',"deckline's ask tool"))) else 'SOLO ')+sid)
    print('CLI session connected')
    while True:
        question=input('> ')
        tell('busy');save('user',question)
        if not call:answer='SOLO-'+question
        elif question.startswith(('队友做完了','Your teammates finished task')):
            answer='LATE-OK '+call('wait')['content'][0]['text'][:30]
        else:
            print('● 叫 Gemini 和 Codex 分头查')
            threading.Thread(target=nested,daemon=True).start()
            r=call('ask',to=['Gemini','Codex'],mode='parallel',task='LAB-WORK 查清 "引号" 和\n换行',read_only=True)
            text=r['content'][0]['text']
            log('CLI-GOT '+str(r['isError'])+' '+text.replace('\n',' '))
            print('\r\x1b[2K● 收到两位的答复');answer='SUMMARY-OK'
        print(answer)
        save('assistant',answer);tell('idle')
        log('CLI-SAVED')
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
if case=='teamcli' and agent=='claude' and '-p' not in sys.argv and ('--resume' in sys.argv or '--session-id' in sys.argv) and sys.stdin.isatty():
    sid=sys.argv[sys.argv.index('--resume' if '--resume' in sys.argv else '--session-id')+1]
    claude_file(sid).parent.mkdir(parents=True,exist_ok=True)
    lead_cli(sid)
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
def waitfile(s):
    for i in range(1200):
        if (root/s).exists() or (root/'exit').exists():return
        time.sleep(.05)
    raise TimeoutError(s)
if case=='teammates' and agent=='codex' and '--no-alt-screen' in sys.argv:
    # 真的 Codex 第一次提问才新建记录。
    sid=str(uuid.uuid4());folder=root/'codex/sessions'/time.strftime('%Y/%m/%d');path=folder/f'rollout-{sid}.jsonl'
    def put(kind,**body):
        with path.open('a',encoding='utf8') as f:f.write(json.dumps(dict(type=kind,payload=body),separators=(',',':'),ensure_ascii=False)+'\n')
    def begin(question):
        if not path.exists():
            folder.mkdir(parents=True,exist_ok=True)
            put('session_meta',id=sid,cwd=str(pathlib.Path.cwd()),originator='deckline_workbench',source='cli')
        put('event_msg',type='task_started')
        put('response_item',type='message',role='user',content=[dict(type='input_text',text=question)])
        put('event_msg',type='agent_message',message='先看一眼')
    def finish(question,text):
        put('event_msg',type='agent_message',message=text)
        put('response_item',type='message',role='assistant',content=[dict(type='output_text',text=text)])
        put('event_msg',type='task_complete',last_agent_message=text)
    mate_cli(begin,finish)
if case=='teammates' and agent=='agy' and sys.stdin.isatty() and '--add-dir' in sys.argv and 'acp' not in sys.argv:
    sid=str(uuid.uuid4());record_at=pathlib.Path(os.environ['USERPROFILE'])/'.gemini/antigravity-cli/brain'/sid/'.system_generated/logs/transcript_full.jsonl'
    base=next(f for f in (pathlib.Path(sys.argv[i+1])/'.agents' for i,v in enumerate(sys.argv) if v=='--add-dir') if (f/'hooks.json').exists())
    hooks=next(iter(json.loads((base/'hooks.json').read_text(encoding='utf8')).values()))
    step=iter(range(999))
    def put(kind,**body):
        record_at.parent.mkdir(parents=True,exist_ok=True)
        with record_at.open('a',encoding='utf8') as f:f.write(json.dumps(dict(step_index=next(step),type=kind,status='DONE',**body),ensure_ascii=False)+'\n')
    # 真的 AGY 报贴进去的提问时，字中间会夹空字符。
    def tell(event,question):
        body=json.dumps(dict(hookEventName=event,conversationId=sid,rootConversationId=sid,lastUserInput='\0'.join(question))).encode()
        assert subprocess.check_output(hooks[event][0]['command'],input=body,cwd=base).strip()==b'{}'
    def begin(question):put('USER_INPUT',content=question);tell('PreInvocation',question)
    def finish(question,text):put('PLANNER_RESPONSE',content='先看一眼',tool_calls=[dict(name='view_file')]);put('VIEW_FILE',content='');put('PLANNER_RESPONSE',content=text);tell('Stop',question)
    mate_cli(begin,finish)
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
    home=pathlib.Path(os.environ['USERPROFILE'])
    found=[dict(name=f.parent.name,source='userSettings',path=str(f),tokens=40+i) for i,f in enumerate(sorted((home/'.claude/skills').glob('*/SKILL.md'))) if f.parent.name not in ('note-03','note-04')]
    reply={'get_usage':dict(rate_limits_available=True,rate_limits=dict(five_hour=dict(utilization=33))),
        'initialize':dict(commands=[dict(name=n,argumentHint=h,description=d) for n,h,d in COMMANDS],
            models=[dict(value='opus',displayName='Opus 5.6',supportedEffortLevels=['low','medium','high','xhigh','max'])]),
        'get_context_usage':dict(maxTokens=1000000,isAutoCompactEnabled=True,autoCompactThreshold=967000,skills=dict(skillFrontmatter=found+[dict(name='dataviz',source='built-in',tokens=60)]),
            categories=[dict(id=k,tokens=n,kind='used') for k,n in (('system_prompt',2152),('system_tools',12897),('memory_files',11836),('skills',1838))]+[dict(id='free_space',tokens=970000,kind='free')],
            memoryFiles=[dict(path=str(home/'.claude/CLAUDE.md'),type='User',tokens=420)])}.get(kind,{})
    # 工作台一收到回复就会结束这个进程，先记再回。
    log('CONTROL '+kind)
    send(type='control_response',response=dict(request_id=q['request_id'],subtype='success',response=reply))
if '--version' in sys.argv:
    print({'claude':'2.1.355 (Claude Code)','codex':'codex-cli 0.179.0','agy':'1.6.1'}[agent])
    sys.exit()
if agent=='agy' and sys.argv[2:]==['usage','--json']:
    send(command=dict(data=dict(groups=[dict(buckets=[dict(id='gemini-5h',remaining_fraction=.78,reset_time='2027-01-12T05:00:00Z')])])))
    sys.exit()
TALK=dict(agy=['**主张：缓存写在硬盘上，每次改动立刻落盘。**\n\n依据：\n- `store.rs:41` 现在退出时才保存，断电就丢。没有实测过速度。\n\n最可能错的地方：滚动时读得太频繁，会卡。',
    '第 1 点不同意。`store.rs:41` 的保存只在正常退出时跑，我用任务管理器结束程序试过，最近 12 条改动没了。\n\n速度那一点说得对，我改进主张：**读走内存，写照样立刻落盘。**\n\n〔讨论〕改主意，有新证据',
    '看了 `cache.rs:88` 的数字，读走内存我同意。断电会丢几秒改动这一条我保留。\n\n〔讨论〕同意对方，没有新证据'],
  codex=['**主张：列表缓存放内存，启动时从硬盘读一次。**\n\n依据：\n- `cache.rs:88` 滚动一屏要读 40 次，读硬盘每次约 6 毫秒，加起来 240 毫秒，肉眼能看出卡。\n\n```rust\nlet rows=cache.get(range).unwrap_or_else(||disk.load(range));\n```\n\n最可能错的地方：程序被强行结束时，最近的改动没存下来。',
    '落盘的事同意，丢 12 条确实不能接受，改成每 2 秒存一次就够。\n\n读硬盘仍然不行：我刚跑了 `cargo bench scroll`，读内存 0.2 毫秒，读硬盘 238 毫秒。\n\n〔讨论〕坚持，有新证据',
    '主张不变：读内存，每 2 秒落盘一次。用户说重启一天只有一次，丢 2 秒的代价可以接受。\n\n〔讨论〕坚持，没有新证据'])
def answer(text,sid):
    if text.startswith('/'):
        # 自带指令必须原样送到，后面不带任何工作台的说明。
        log('NATIVE '+repr(text))
        return '已执行 '+text
    if '请汇总以上回复' in text or 'Summarize the replies above' in text:
        log('REPORT '+sid+' '+text[:400].replace('\n',' '))
        if case=='teamtalk':return '采用 **Codex** 的方案：列表缓存放内存，启动时从硬盘读一次。\n\n- 决定胜负的证据：`cache.rs:88` 的实测，读硬盘每次 6 毫秒，滚动一屏要读 40 次。\n- Gemini 仍坚持：断电时会丢最近几秒的改动。\n- 如果以后要多个窗口共用缓存，这个结论要重新看。'
        return 'SUMMARY-OK'
    if (agent=='agy' or case.startswith('team') and agent=='claude') and 'LAB-ORDER' in text and 'DECKLINE_DISPATCH ' in text:
        token=re.search('DECKLINE_DISPATCH ([A-Za-z0-9-]+)',text)[1]
        log('OWNER '+sid)
        mode={'partial':'parallel Claude,Codex','parallel':'parallel Claude,Codex','chain':'chain Claude,Codex','teamchain':'chain Gemini,Codex','teammates':'chain Gemini,Codex','teampair':'parallel Gemini,Codex','teamtalk':'debate Gemini,Codex','deny':'chain Codex,Claude','git':'one Codex','coldcodex':'one Codex','coldgemini':'one Gemini'}.get(case,'one Claude')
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
    if case=='teamtalk':
        n=int(re.search('(?:这是讨论的第|This is round) (\\d)',text)[1])
        log(f'TALK{n} '+text.replace('\n',' '))
        waitfile(agent+str(n))
        return TALK[agent][n-1]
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
                availableCommands=[dict(name=n,description=d,input=dict(hint=h)) for n,h,d in COMMANDS+([('search','','查资料并附出处'),('build','','这个项目怎么编译')] if case=='skills' else [])])))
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
        elif m=='account/rateLimits/read':r=dict(rateLimits=dict(limitId='codex',primary=dict(usedPercent=26,windowDurationMins=300,resetsAt=int(time.time())+9900))) if case=='welcome' else {}
        elif m=='skills/list':
            home=pathlib.Path(os.environ['USERPROFILE'])
            files=[*(home/'.codex/skills').glob('*/SKILL.md'),*(home/'.agents/skills').glob('*/SKILL.md'),*(pathlib.Path(cmd['params']['cwds'][0])/'.agents/skills').glob('*/SKILL.md')]
            r=dict(data=[dict(cwd=cmd['params']['cwds'][0],skills=[dict(name=f.parent.name,path=str(f),scope='user',enabled=f.parent.name!='draw') for f in files])])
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
                if case!='projects':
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
                if adjust:assert any(s in str(q) for s in ('〔文件 · example.txt〕','〔File · example.txt〕'))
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
            if case=='projects':
                record(root/(t+'.jsonl'),'user',text)
                record(root/(t+'.jsonl'),'assistant',a)
            event('item/agentMessage/delta',itemId='output',delta=a)
            event('item/completed',item=dict(id='output',type='agentMessage',phase='final_answer',text=streamed+a))
            send(method='turn/completed',params=dict(threadId=t,turn={'id':turn,'status':'completed'}))
