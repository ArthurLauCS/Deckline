"""在私有桌面驱动指定的编译版。只向本次创建的窗口投递消息。

使用 run.py 准备模拟 CLI 和不同协议的 Host。tour 和 tourcli 用默认的一栏布局，按钮位置按窗口宽度算。
设 LAB_COLUMNS=1 时其余场景也只放一栏，用来检查队友开在没显示的那一栏时照常工作。
其余场景用可选的「两栏会话 + 项目放到第二块屏幕」，坐标以双屏、100% 缩放、
主窗口客户区 1918 × 1031 为基准，其他显示配置需要重新量取按钮位置。
"""
import ctypes as c
from ctypes import wintypes as w
import json, os, pathlib, shutil, struct, subprocess, sys, time, uuid
from PIL import Image, ImageChops

here=pathlib.Path(__file__).resolve().parent
lab=pathlib.Path(os.environ['LAB_ROOT'])
if len(sys.argv)!=2 or not sys.argv[1].isalpha() or not __debug__:
    raise SystemExit('请使用 run.py 运行场景，保留断言')
root=lab/(sys.argv[1]+str(os.getpid())+'-'+str(time.time_ns()))
if sys.argv[1] in ('terminalclaude','terminalclear'):root=lab/('c'+str(os.getpid()))
root.mkdir()
case=sys.argv[1]
print(root,flush=True)
theme=os.environ.get('LAB_THEME','warm')
os.environ['DECKLINE_TEST_SEQ']='1'
release=pathlib.Path(os.environ['DECKLINE_E2E_RELEASE'])
single=os.environ.get('LAB_COLUMNS')=='1' or sys.argv[1]=='terminalclear'
ui=release/'deckline-workbench.exe'
host=release/'deckline-host.exe'
os.environ['LAB_HOST']=str(host)
adjusting=case.startswith(('restrict','withdraw'))
agents=not adjusting and case not in ('native','late','quota','restart','restarthalf','delay','rapid','tour','tourcli','toursmall','split','image','stress','scroll','ask','queue','swap','layout','quit','wrong','crash','reboot','taskbar','skills','welcome')
# 只给开发时看效果用。skills 改用本机真实的技能目录和客户端，全部只读，不发消息；teamcli 让真的三家协作一次，会用掉一点额度。
real=case in ('skills','teamcli') and os.environ.get('LAB_REAL')=='1'
home,paths=os.environ['USERPROFILE'],os.environ['PATH']
if case in ('terminal','editor'):agents=False
# 多方协作的场景从团队会话出发，其余保持默认的单人。
team=agents and case not in ('providers','finder') and not case.startswith('terminal') or adjusting
if (agents or case in ('rapid','skills','welcome')) and not real:
    for n in ('claude','agy'):shutil.copy(lab/'shim.exe',root/(n+'.exe'))
if adjusting:shutil.copy(lab/'shim.exe',root/'agy.exe')
if case in ('git','deny'):shutil.copy(lab/'shim.exe',root/'git.exe')
os.environ.update(LAB_PY=sys.executable,LAB_AGENT=str(here/'mock.py'),LAB_CASE=case,PYTHONUTF8='1')
tool=shutil.which('git')
for key in ['DECKLINE_REAL_GIT','DECKLINE_REAL_GLAB','DECKLINE_REAL_GH','CODEX_THREAD_ID','DECKLINE_GIT_AGENT']:os.environ.pop(key,None)
if not real:(root/'codex.cmd').write_text('@echo off\n"'+sys.executable+'" -u "'+str(here/'mock.py')+'" codex'+' %*'+'\n')
os.environ.update(DECKLINE_DATA_DIR=str(root),DECKLINE_HOST_PIPE=root.name,DECKLINE_HOST_IDLE_MS='3500',LOCALAPPDATA=str(root),APPDATA=str(root),USERPROFILE=str(root),HOME=str(root),CODEX_HOME=str(root/'codex'),PATH=str(root)+r';C:\Windows\System32;C:\Windows'+(';'+str(pathlib.Path(tool).parent) if case.startswith(('tour','split','skills','finder')) else ''))
if real:os.environ.update(USERPROFILE=home,HOME=home,PATH=paths);os.environ.pop('CODEX_HOME')
# 不读取真实账号、启动器或宿主进程所在工作区的配置。
config=root/'.claude'
config.mkdir()
(config/'settings.json').write_text(json.dumps(dict(model='opus',effortLevel='medium')),encoding='utf8')
if real:os.environ.pop('CLAUDE_CONFIG_DIR',None)
else:os.environ['CLAUDE_CONFIG_DIR']=str(config)
for key in list(os.environ):
    if key.startswith('ORCA_') or key in ('DECKLINE_TOKEN','DECKLINE_PIPE','DECKLINE_CLAUDE_ID','DECKLINE_CLAUDE_MODE'):
        os.environ.pop(key)
os.chdir(root)
u=c.windll.user32
u.CreateDesktopW.restype=c.c_void_p;u.ChildWindowFromPointEx.argtypes=[w.HWND,w.POINT,w.UINT];u.ChildWindowFromPointEx.restype=c.c_void_p
desktop=u.CreateDesktopW(root.name,None,None,0,0x10000000,None)
assert desktop and u.SetThreadDesktop(c.c_void_p(desktop))
u.SetProcessDpiAwarenessContext(c.c_void_p(-4))
cb=c.WINFUNCTYPE(w.BOOL,w.HWND,w.LPARAM)
def windows(pid,parent=None):
    found=[]
    @cb
    def enum(h,p):
        process=w.DWORD()
        u.GetWindowThreadProcessId(h,c.byref(process))
        if process.value==pid:
            name=c.create_unicode_buffer(200)
            u.GetClassNameW(h,name,200)
            if u.IsWindowVisible(h): found.append((h,name.value))
        return True
    if parent:u.EnumChildWindows(parent,enum,0)
    else:u.EnumDesktopWindows(c.c_void_p(desktop),enum,0)
    return found
def wait(fn,limit=6):
    start=time.monotonic()
    while time.monotonic()-start<limit:
        v=fn()
        if v:return v
        time.sleep(.025)
    raise Exception('timeout '+str(windows(procs[-1].pid))+' '+calls()[-350:])
def calls():
    return ''.join(p.read_text(encoding='utf8') for p in root.glob('calls-*.txt'))
def text(h):
    buf=c.create_unicode_buffer(256)
    u.SendMessageW(h,13,256,buf)
    return buf.value
def settext(h,s):assert u.SendMessageW(h,12,0,s)
def edit(p,frame,side=0):
    edits=[]
    for h,n in windows(p.pid,frame):
        if n.lower()=='edit':
            r=w.RECT()
            u.GetWindowRect(h,c.byref(r))
            if r.bottom-r.top>30:edits.append((r.left,h))
    # 一栏布局里藏着的那一栏和看得见的叠在一起，只取看得见的。
    if single:edits=[e for e in edits if u.IsWindowVisible(e[1])] or edits
    return sorted(edits)[side][1] if edits else None
procs=[]
class Process:
    def __init__(self,exe=None,args=()):
        exe=str(exe or ui)
        k=c.windll.kernel32
        si=c.create_string_buffer(104)
        name=c.create_unicode_buffer(root.name)
        struct.pack_into('I',si,0,104)
        struct.pack_into('Q',si,16,c.addressof(name))
        pi=c.create_string_buffer(24)
        command=c.create_unicode_buffer(subprocess.list2cmdline([exe,*args])) if args else None
        assert k.CreateProcessW(exe,command,None,None,False,0,None,None,si,pi),k.GetLastError()
        h,thread,self.pid,_=struct.unpack('QQII',pi)
        self.handle=c.c_void_p(h)
        k.CloseHandle(c.c_void_p(thread))
    def poll(self):
        result=w.DWORD()
        c.windll.kernel32.GetExitCodeProcess(self.handle,c.byref(result))
        self.returncode=result.value
        return None if result.value==259 else result.value
    def wait(self,timeout):
        if c.windll.kernel32.WaitForSingleObject(self.handle,int(timeout*1000)):raise subprocess.TimeoutExpired('test',timeout)
        return self.poll()
    def terminate(self):c.windll.kernel32.TerminateProcess(self.handle,1)
def start(exe=None,chat=True):
    """启动并等窗口出来。停在 CLI 的会直接回到 CLI，没有输入框可等，`chat` 传假。"""
    p=Process(exe)
    procs.append(p)
    def find():
        assert p.poll() is None, ('unexpected exit',p.returncode)
        return next((h for h,n in windows(p.pid) if n=='DecklineWorkbench'),None)
    frame=wait(find)
    draft=wait(lambda:edit(p,frame)) if chat else None
    time.sleep(.38)
    return p,frame,draft
def close(h):assert u.PostMessageW(h,16,0,0)
class Blob(c.Structure):_fields_=[("n",w.DWORD),("p",c.c_void_p)]
class Aead(c.Structure):_fields_=[('size',w.DWORD),('version',w.DWORD),('nonce',c.c_void_p),('nn',w.DWORD),('aad',c.c_void_p),('an',w.DWORD),
    ('tag',c.c_void_p),('tn',w.DWORD),('mac',c.c_void_p),('mn',w.DWORD),('ca',w.DWORD),('cd',c.c_uint64),('flags',w.DWORD)]
def decode(b):return unseal(b).decode()
def unseal(b):
    if b.startswith(b'DLAES1\0'):
        # 密钥由 DPAPI 保护，正文是 AES-256-GCM，和 protected.rs 一致。
        end=11+struct.unpack('<I',b[7:11])[0]
        key=unseal(b[11:end])
        nonce,tag,body=(c.create_string_buffer(x,len(x)) for x in (b[end:end+12],b[end+12:end+28],b[end+28:]))
        info=Aead(c.sizeof(Aead),1,c.addressof(nonce),12,None,0,c.addressof(tag),16)
        handle,size,out=c.c_void_p(),w.DWORD(),c.create_string_buffer(len(body))
        assert c.windll.bcrypt.BCryptGenerateSymmetricKey(c.c_void_p(481),c.byref(handle),None,0,key,32,0)==0
        assert c.windll.bcrypt.BCryptDecrypt(handle,body,len(body),c.byref(info),None,0,out,len(body),c.byref(size),0)==0
        c.windll.bcrypt.BCryptDestroyKey(handle)
        return out.raw
    dst=Blob()
    buf=c.create_string_buffer(b)
    assert c.windll.crypt32.CryptUnprotectData(c.byref(Blob(len(b),c.addressof(buf))),None,None,None,None,1,c.byref(dst))
    s=c.string_at(dst.p,dst.n)
    c.windll.kernel32.LocalFree(c.c_void_p(dst.p))
    return s

wb=root/'Deckline/Workbench'
desk=wb/'desk.bin'
def prefs(more=''):
    """写好界面设置。tour 留着默认布局，其余场景明确选两栏和第二块屏幕。"""
    wb.mkdir(parents=True,exist_ok=True)
    # toursmall 模拟旧版留下的双屏设置：没选过布局，升级后应回到一个窗口。
    chosen='' if case in ('tour','tourcli','split','skills','finder','projects','teamchain','teampair','teamtalk','teamcli','teammates','terminalclear') else 'dock|true|true|626|0|0\n'+('' if case=='toursmall' else 'columns|'+os.environ.get('LAB_COLUMNS','2')+'\nreview|0\n')
    (wb/'projects.txt').write_text('theme|'+theme+'\nlanguage|'+os.environ.get('LAB_LANGUAGE','zh')+'\n'+chosen+more,encoding='utf8')
if case!='welcome':prefs(('team_flow|auto\n' if team else '')+('mates_of_chat|cli\nmates_of_cli|cli\n' if case=='teammates' or os.environ.get('LAB_MATES')=='cli' else ''))
def saved():
    """工作台正把新存的那份换上来时，这一下读不到，等一等再读。"""
    for _ in range(20):
        try:return desk.read_bytes()
        except PermissionError:time.sleep(.05)
    return desk.read_bytes()
def snapshot():
    b=saved()
    if not b.startswith(b'DLWB3\0'):return json.loads(decode(b))
    i=10+struct.unpack('<I',b[6:10])[0]
    parts=decode(b[10:i]).split('\n')
    content=parts[1]
    for j in range(2,len(parts),2):
        n=int(parts[j])
        content+='\n'+decode(b[i:i+n]).split('/',2)[2]+'\n'+parts[j+1]
        i+=n
    return json.loads(content)
def rows():return snapshot()['desks'][0]['panes']
def orders():return json.loads(snapshot()['orders'])
def touch(s):(root/s).touch()
def initial_config():
    # 这些场景测发送后的工作流，首发要等测试客户端确实返回配置。启动期间的发送另有用例。
    wait(lambda:'account/rateLimits/read' in calls() and (not adjusting or 'agy catalog-ready' in calls()))
    time.sleep(.12)
def submit(d,s):
    settext(d,s)
    u.SendMessageW(u.GetParent(d),0x8004,0,0)
    # 模型配置还在读时点发送，读完会自动发出。
    try:wait(lambda:not text(d),4)
    except Exception:
        grab(u.GetParent(d),'unsent')
        raise AssertionError('提交后草稿仍在 '+text(d))
def stop(p,h,quick=True,limit=5):
    u.SendMessageW(h,16,int(quick),0)
    assert p.wait(limit)==0
def result():
    r=rows()[1][0]['relay']
    print('owner',str(r)[:450])
    return r['history'][-1]
def report():
    wait(lambda:'REPORT' in calls(),10)
    time.sleep(.7)
    assert calls().count('REPORT')==1
    assert calls().split('REPORT ')[1].split()[0]==calls().split('OWNER ')[1].split()[0]
    assert 'RESULT-' in calls().split('REPORT ')[1]
def livehost():
    q=Process(host)
    procs.append(q)
    time.sleep(.22)
    assert q.poll()==None
    return q
def seed(data):
    b=json.dumps(data,ensure_ascii=False).encode()
    dst=Blob()
    buf=c.create_string_buffer(b)
    assert c.windll.crypt32.CryptProtectData(c.byref(Blob(len(b),c.addressof(buf))),None,None,None,None,1,c.byref(dst))
    desk.write_bytes(c.string_at(dst.p,dst.n))
    c.windll.kernel32.LocalFree(c.c_void_p(dst.p))
def client(h):
    r=w.RECT()
    u.GetClientRect(h,c.byref(r))
    return r.right,r.bottom
def grab(h,name,icon=None):
    g=c.windll.gdi32
    width,height=(32,32) if icon else client(h)
    dc=u.GetDC(h)
    mem=g.CreateCompatibleDC(dc)
    bmp=g.CreateCompatibleBitmap(dc,width,height)
    old=g.SelectObject(mem,bmp)
    if icon:
        g.PatBlt(mem,0,0,width,height,0x42)
        assert u.DrawIconEx(mem,0,0,icon,width,height,0,None,3)
    else:assert u.PrintWindow(h,mem,3)
    raw=c.create_string_buffer(width*height*4)
    info=struct.pack('IiiHHIIiiII',40,width,-height,1,32,0,0,0,0,0,0)
    assert g.GetDIBits(mem,bmp,0,height,raw,info,0)
    im=Image.frombytes('RGB',(width,height),raw.raw,'raw','BGRX')
    g.SelectObject(mem,old)
    g.DeleteObject(bmp)
    g.DeleteDC(mem)
    u.ReleaseDC(h,dc)
    im.save(pathlib.Path(os.environ['LAB_RESULTS'])/(case+'-'+theme+'-'+os.environ.get('LAB_LANGUAGE','zh')+'-'+name+'.png'))
    print(name,h,width,height,flush=True)
    return im
def click(h,x,y):
    xy=(int(y)<<16)+int(x)
    for m,b in [(512,0),(513,1),(514,0)]:u.SendMessageW(h,m,b,xy)
    time.sleep(.28)
def drop(h,document=False):
    k=c.windll.kernel32
    k.GlobalAlloc.restype=k.GlobalLock.restype=c.c_void_p
    if document:
        path=root/'example.txt'
        path.write_text('引用内容：让 Claude 去修改。',encoding='utf8')
    else:
        path=root/'pic.png'
        Image.effect_noise((1100,1100),55).save(path)
    data=struct.pack('<IiiII',20,0,0,0,1)+(str(path)+'\0\0').encode('utf-16-le')
    handle=c.c_void_p(k.GlobalAlloc(0x42,len(data)))
    address=k.GlobalLock(handle)
    c.memmove(address,data,len(data))
    k.GlobalUnlock(handle)
    assert u.PostMessageW(h,0x233,handle,0)
    time.sleep(.8)
def extras():
    global host
    if case=='wrong':host=lab/'mismatch-build/release/deckline-host.exe'
    bg=livehost()
    p,h,d=start()
    a=u.GetParent(d)
    if case=='editor':
        # 在独立桌面、独立用户数据和空项目里验证，避免连接用户已开的编辑器。
        initial_config()
        submit(d,'CHAT-WHILE-OPENING-EDITOR')
        wait(lambda:'codex RUNNING' in calls())
        code=pathlib.Path(os.environ['LAB_CODE'])
        assert code.is_absolute() and code.name.lower()=='code.exe' and code.is_file()
        folder=root/'sample'
        folder.mkdir()
        (folder/'readme.txt').write_text('Deckline test')
        editor=Process(code,['--disable-extensions','--disable-telemetry','--skip-welcome','--skip-release-notes',
                             '--user-data-dir',str(root/'code-profile'),'--extensions-dir',str(root/'extensions'),str(folder)])
        procs.append(editor)
        def opened():
            assert p.poll() is None and editor.poll() is None
            return next((hw for hw,name in windows(editor.pid) if name=='Chrome_WidgetWin_1' and 'sample' in text(hw).lower()),None)
        try:
            window=wait(opened,24)
            for n in range(3):
                click(a,40,client(a)[1]-16)
                grab(a,'editor-models'+str(n))
                u.SendMessageW(a,0x100,27,0)
                assert p.poll() is None
            touch('codex')
            wait(lambda:'codex DONE' in calls())
            time.sleep(.5)
            grab(a,'editor-done')
            assert p.poll() is None
            close(window)
            editor.wait(8)
            stop(p,h)
        finally:
            if editor.poll() is None:
                for hw,name in windows(editor.pid):
                    if name=='Chrome_WidgetWin_1':close(hw)
                try:editor.wait(5)
                except subprocess.TimeoutExpired:editor.terminate()
        return
    if case=='terminalclear':
        # 全程留在 CLI 里用：在跑时侧栏要一直动，/clear 后页签跟着换，原来那条收进会话列表，重开后回到 CLI。
        wait(lambda:'claude CONTROL get_usage' in calls())
        time.sleep(.45)
        touch('claude')
        submit(d,'BEFORE-CLI')
        wait(lambda:'claude DONE' in calls())
        time.sleep(.45)
        def typed(s):
            for ch in s+'\r':u.SendMessageW(a,0x102,ord(ch),0)
        side=child(p,h,'DecklineProjects')
        def moving(name):
            """隔一小会儿截两张侧栏，返回有多少像素变了。展开时只看底部的「进度」按钮，别处的未读描边不算。"""
            x=grab(side,name)
            time.sleep(.17)
            y=grab(side,name)
            change=ImageChops.difference(x,y).convert('L')
            if wide:change=change.crop((0,change.height-60,change.width,change.height))
            return sum(1 for v in change.getdata() if v>8)
        for wide in (True,False):
            click(a,*header(a)['cli'])
            wait(lambda:'CLI-READY' in calls(),10)
            time.sleep(.7)
            (root/'slow-done').unlink(missing_ok=True)
            typed('SLOW')
            wait(lambda:calls().count('CLI-SLOW')==(1 if wide else 2))
            time.sleep(.7)
            grab(h,'running' if wide else 'rail-window')
            changed=moving('running-side' if wide else 'rail')
            print('在跑时侧栏变化的像素',changed,flush=True)
            assert changed>0,'CLI 里在跑，侧栏却不动'
            touch('slow-done')
            wait(lambda:calls().count('CLI-SAVED SLOW')==(1 if wide else 2))
            time.sleep(.9)
            click(a,*header(a)['chat'])
            time.sleep(.4)
            titlebar(p,h,'sidebar')
            time.sleep(.4)
        click(a,*header(a)['cli'])
        time.sleep(.4)
        typed('/clear')
        wait(lambda:'CLI-CLEARED' in calls())
        time.sleep(1.2)
        grab(h,'cleared')
        old,new=calls().split('CLI-READY ')[1].split()[0],calls().split('CLI-CLEARED ')[1].split()[0]
        typed('AFTER-CLEAR')
        wait(lambda:'CLI-SAVED AFTER-CLEAR' in calls())
        time.sleep(1)
        grab(h,'after-clear')
        click(a,*header(a)['chat'])
        time.sleep(.7)
        grab(h,'after-clear-chat')
        click(a,*header(a)['cli'])
        time.sleep(.4)
        close(h)
        assert p.wait(9)==0
        kept=[r for r in sum(rows(),[]) if r['cli']]
        assert len(kept)==1 and new in json.dumps(kept[0]) and kept[0]['title']=='AFTER-CLEAR',kept
        assert not any(old in json.dumps(r) for r in sum(rows(),[]))
        opened=calls().count('CLI-READY')
        p,h,_=start(chat=False)
        wait(lambda:calls().count('CLI-READY')==opened+1,12)
        assert 'CLI-READY '+new in calls()
        time.sleep(.8)
        grab(h,'reopened')
        # 彻底退出也要先把 CLI 收好，下次还回到 CLI。
        assert u.PostMessageW(h,0x8000+165,0,0)
        assert p.wait(12)==0
        assert [r['cli'] for r in sum(rows(),[]) if new in json.dumps(r)]==[True]
        return
    if case.startswith('terminal'):
        agent=case[8:] or 'codex'
        if agent=='codex':initial_config()
        else:
            # 一栏布局不会替藏着的那一栏启动 Gemini。
            wait(lambda:('claude CONTROL initialize' if single else 'agy catalog-ready') in calls())
            time.sleep(.45)
            if agent=='agy':
                d=edit(p,h,-1)
                a=u.GetParent(d)
        touch(agent)
        submit(d,'BEFORE-CLI')
        wait(lambda:agent+' DONE' in calls())
        time.sleep(.45)
        # 再开一个标签，回到第一个。
        submit(d,'/new')
        settext(d,'SECOND-TAB')
        width,height=client(a)
        first,second=60,350 if agent=='claude' else 200
        click(a,first,16)
        assert not text(d)
        settext(d,'DRAFT-KEPT')
        switch=header(a)
        shown=lambda:bool(u.IsWindowVisible(d))
        def flip(chat):
            """点一次切换，返回画面换过去用了多少毫秒。"""
            begin=time.perf_counter()
            x,y=map(int,switch['chat' if chat else 'cli'])
            for m,b in [(513,1),(514,0)]:u.SendMessageW(a,m,b,(y<<16)+x)
            while shown()!=chat:
                assert time.perf_counter()-begin<2,('没有切过去',chat)
                time.sleep(.001)
            return (time.perf_counter()-begin)*1000
        grab(a,'before')
        first_open=flip(False)
        wait(lambda:'CLI-READY' in calls(),10)
        time.sleep(.6)
        grab(a,'cli')
        # 来回切换不关 CLI，不用等。
        spent=[flip(i%2==0) for i in range(12)]
        assert calls().count('CLI-READY')==1 and text(d)=='DRAFT-KEPT'
        print('打开 %.0f 毫秒，来回切换'%first_open,' '.join('%.0f'%x for x in spent),flush=True)
        # 最后一次停在 CLI。CLI 开着时标签照样能点，再点回来还是原来的 CLI。
        assert not shown()
        click(a,second,16)
        assert shown() and text(d)=='SECOND-TAB',text(d)
        grab(a,'second')
        click(a,first,16)
        assert not shown()
        grab(h,'window')
        full=w.RECT()
        u.GetWindowRect(h,c.byref(full))
        u.SetWindowPos(h,0,0,0,944,790,0x16)
        time.sleep(.35)
        grab(h,'narrow')
        u.SetWindowPos(h,0,0,0,full.right-full.left,full.bottom-full.top,0x16)
        time.sleep(.35)
        assert client(a)==(width,height)
        # 旁边那一栏也照样能用。
        if not single:
            other=u.GetParent(edit(p,h,0 if agent=='agy' else -1))
            assert other!=a
            settext(edit(p,h,0 if agent=='agy' else -1),'OTHER-PANE')
            click(other,120,client(other)[1]-80)
        for ch in 'SESSION-ROUNDTRIP':u.SendMessageW(a,0x102,ord(ch),0)
        u.SendMessageW(a,0x102,13,0)
        wait(lambda:'CLI-SAVED' in calls())
        time.sleep(1.2)
        grab(a,'answered')
        flip(True)
        time.sleep(.3)
        wait(lambda:'session/load' in calls() if agent=='agy' else True)
        time.sleep(1.5 if agent=='agy' else .3)
        grab(a,'after')
        assert text(d)=='DRAFT-KEPT' and calls().count(agent+' WORK')==1
        # 从聊天发消息：闲着的 CLI 先退出，再由聊天接着写同一条会话。
        flip(False)
        wait(lambda:calls().count('CLI-READY')==(2 if agent=='agy' else 1),12)
        time.sleep(1.2)
        flip(True)
        begin=time.perf_counter()
        submit(d,'AFTER-CLI')
        wait(lambda:calls().count(agent+' WORK')==2)
        print('发送到开始回答 %.0f 毫秒'%((time.perf_counter()-begin)*1000),flush=True)
        assert 'CLI-GONE' in calls()
        wait(lambda:calls().count(agent+' DONE')==2)
        time.sleep(.6)
        grab(a,'sent')
        # CLI 正在回答时从聊天点发送：不打断它，草稿留着，答完再发。
        if agent!='agy':
            opened=calls().count('CLI-READY')
            flip(False)
            wait(lambda:calls().count('CLI-READY')==opened+1,12)
            time.sleep(1.2)
            for ch in 'SLOW\r':u.SendMessageW(a,0x102,ord(ch),0)
            wait(lambda:'CLI-SLOW' in calls())
            time.sleep(.7)
            flip(True)
            settext(d,'WHILE-BUSY')
            u.SendMessageW(a,0x8004,0,0)
            time.sleep(.8)
            grab(a,'held')
            assert text(d)=='WHILE-BUSY' and calls().count(agent+' WORK')==2
            touch('slow-done')
            wait(lambda:calls().count(agent+' WORK')==3)
            wait(lambda:calls().count(agent+' DONE')==3 and not text(d))
            time.sleep(.6)
            grab(a,'released')
        settext(d,'DRAFT-KEPT')
        # CLI 开着时直接关窗，先把会话接回来存好，再正常退出。
        opened=calls().count('CLI-READY')
        flip(False)
        wait(lambda:calls().count('CLI-READY')==opened+1,12)
        time.sleep(1.2)
        assert not u.IsWindowVisible(d)
        close(h)
        assert p.wait(9)==0
        saved=[r for side in rows() for r in side if r['draft']['text']=='DRAFT-KEPT']
        assert len(saved)==1 and (saved[0]['id'] or saved[0]['gemini'])
        return
    if case=='providers':
        # 指令表由客户端给出，选中后原样送到，单人会话不附加任何说明。
        wait(lambda:'agy catalog-ready' in calls())
        u.SetWindowPos(h,0,0,0,944,790,0x16)
        time.sleep(.35)
        for agent,box,name in [('claude',d,'doctor'),('agy',edit(p,h,-1),'compact')]:
            pane=u.GetParent(box)
            u.SendMessageW(box,0x102,ord('/'),0)
            time.sleep(.1)
            grab(pane,agent+'-loading')
            wait(lambda:agent+(' CONTROL initialize' if agent=='claude' else ' session/new') in calls())
            time.sleep(.6)
            grab(pane,agent+'-menu')
            for ch in name:u.SendMessageW(box,0x102,ord(ch),0)
            time.sleep(.2)
            grab(pane,agent+'-filter')
            u.SendMessageW(pane,0x8004,0,0)
            wait(lambda:agent+" NATIVE '/"+name+"'" in calls())
            time.sleep(.5)
            grab(pane,agent+'-done')
            assert not text(box) and ' WORK' not in calls()
            submit(box,'/usage')
            time.sleep(.25)
            grab(pane,agent+'-usage')
            u.SendMessageW(pane,0x100,27,0)
            for ch in '/lab-skill':u.SendMessageW(box,0x102,ord(ch),0)
            time.sleep(.2)
            u.SendMessageW(pane,0x8004,0,0)
            time.sleep(.2)
            assert text(box)=='/lab-skill ',repr(text(box))
        assert "FOLDERS ['skills']" in calls()
        stop(p,h)
        return
    if case=='native':
        initial_config()
        for width in (1440,944):
            u.SetWindowPos(h,0,0,0,width,790,0x16)
            time.sleep(.35)
            u.SendMessageW(d,0x102,ord('/'),0)
            time.sleep(.18)
            grab(a,str(width)+'-menu')
            submit(d,'/compact')
            wait(lambda:calls().count('NATIVE thread/compact/start')==(1 if width==1440 else 2))
            time.sleep(.5)
            grab(a,str(width)+'-compact')
        submit(d,'/review')
        wait(lambda:'NATIVE review/start' in calls())
        time.sleep(.5)
        grab(a,'review')
        assert 'RUNNING' not in calls()
        for command in ('/permissions','/team'):
            submit(d,command)
            menu=wait(lambda:next((hw for hw,n in windows(p.pid,h) if n=='DecklineProjectMenu'),None))
            time.sleep(.3)
            grab(h,command[1:])
            if command=='/team':
                u.SendMessageW(menu,0x201,1,(90<<16)|40)
                u.SendMessageW(menu,0x202,0,(90<<16)|40)
                time.sleep(.3)
                grab(a,'team-on')
            else:u.SendMessageW(menu,0x100,27,0)
            wait(lambda:not any(n=='DecklineProjectMenu' for _,n in windows(p.pid,h)))
        stop(p,h)
        assert rows()[0][0]['team']=='auto' and 'team_flow|auto' in (wb/'projects.txt').read_text(encoding='utf8')
        return
    if case=='wrong':
        settext(d,'keep')
        u.SendMessageW(a,0x8004,0,0)
        time.sleep(.4)
        grab(a,'before')
        assert text(d)=='keep'
        assert bg.wait(4)==0
        time.sleep(2.3)
        submit(d,'after')
        wait(lambda:'RUNNING' in calls())
        touch('codex')
        time.sleep(.55)
    if case=='quit':
        second=Process()
        procs.append(second)
        assert second.wait(4)==0
        for middle in (True,False):
            u.SendMessageW(h,0x8000+165,0,0)
            old=p
            if not middle:assert old.wait(5)==0
            p,h,d=start()
            assert old.wait(5)==0 and bg.wait(4)==0
        submit(d,'quit-test')
        wait(lambda:'RUNNING' in calls())
        touch('codex')
        time.sleep(.6)
    if case=='crash':
        bg.terminate()
        bg.wait(2)
        time.sleep(1.2)
        submit(d,'restart')
        wait(lambda:'RUNNING' in calls())
        touch('codex')
        time.sleep(.6)
    if case=='layout':
        for w0 in (1440,944):
            u.SetWindowPos(h,0,0,0,w0,790,0x16)
            time.sleep(.45)
            width,height=client(a)
            im=grab(a,str(w0))
            r=w.RECT()
            u.GetWindowRect(d,c.byref(r))
            pt=w.POINT(r.left,r.top)
            u.ScreenToClient(a,c.byref(pt))
            # 宽窗悬停在底栏中段看分支和路径，窄窗没有这一段，改看权限按钮的说明。
            # 路径随临时目录变化，提示可能多折一行。检查整块区域，排除截到一半的画面。
            hover,least=(480,64) if width>700 else (222,36)
            def tooltip(rect):
                if not rect:return False
                x,y,right,bottom=rect
                return x==12 and right==width-12 and bottom==590 and height//2<=y<=bottom-least
            for trial in range(14):
                # 私有桌面没有真实指针，系统会立即投递离开消息。先让一小批悬停和绘制连续入队。
                for _ in range(24):
                    u.PostMessageW(a,512,0,((height-13)<<16)+hover)
                    u.PostMessageW(a,15,0,0)
                time.sleep(.016)
                im2=grab(a,str(w0)+'-hover')
                rect=ImageChops.difference(im,im2).crop((0,0,width,pt.y-4)).getbbox()
                if tooltip(rect):break
                time.sleep(.08)
            print('edit top',pt.y,'card',rect)
            assert tooltip(rect) and rect[3]<=pt.y-4
    if case=='ask':
        stop(p,h)
        data=snapshot()
        data['desks'][0]['panes'][0][0].update(full=False,review=True)
        seed(data)
        p,h,d=start()
        submit(d,'ask')
        wait(lambda:'ASK 71' in calls())
        time.sleep(.5)
        stop(p,h)
        p,h,d=start()
        a=u.GetParent(d)
        time.sleep(.4)
        grab(a,'file')
        click(a,861,901)
        grab(a,'allow')
        click(a,322,900)
        click(a,821,900)
        wait(lambda:'ASK 72' in calls())
        # 旧审批区域的重复点击不能提交新问题。
        click(a,322,900)
        assert calls().count('REPLY')==1
        time.sleep(.4)
        stop(p,h)
        p,h,d=start()
        a=u.GetParent(d)
        time.sleep(.55)
        for event in (4,18,7): u.SendMessageW(h,0x218,event,0)
        time.sleep(.3)
        grab(a,'question')
        for n in range(2):
            click(a,90,810)
            click(a,821,901)
        wait(lambda:'REPLY' in calls() and 'BIG' in calls())
        touch('codex')
        time.sleep(.6)
        assert calls().count('REPLY')==2 and "'decision': 'accept'" in calls() and 'BLUE' in calls()
        print([s for s in calls().splitlines() if 'REPLY' in s])
        assert bg.poll()==None
    if case=='queue':
        stop(p,h)
        data=snapshot()
        pane=data['desks'][0]['panes'][0]
        from copy import deepcopy
        other=deepcopy(pane[0])
        other.update(number=2,current=False,title='other',name='other',draft=dict(text='second tab',files=[]))
        pane.append(other)
        pane[0].update(redirect=False)
        seed(data)
        p,h,d=start()
        a=u.GetParent(d)
        submit(d,'QUEUE')
        wait(lambda:'RUNNING' in calls())
        time.sleep(.35)
        grab(a,'first')
        width,height=client(a)
        click(a,width-198,height-136)
        submit(d,'steer-one')
        wait(lambda:'STEER' in calls())
        time.sleep(.4)
        click(a,width-128,height-136)
        drop(a)
        grab(a,'with-file')
        submit(d,'queued')
        settext(d,'later')
        click(a,240,18)
        grab(a,'tab')
        assert text(d)=='second tab'
        stop(p,h)
        p,h,d=start()
        assert text(d)=='second tab'
        click(u.GetParent(d),55,18)
        assert text(d)=='later'
        touch('codex')
        time.sleep(.75)
        stop(p,h)
        a,b=rows()[0]
        print([len(x['files']) for x in a['spare']],a['draft'])
        assert len(a['spare'][0]['files'])==1
        assert a['draft']['text']=='later' and b['draft']['text']=='second tab' and [x['text'] for x in a['spare']]==['queued']
        assert calls().count('STEER')==1 and 'steer-one' in calls()
        return
    if case=='image':
        stop(p,h)
        import io,base64
        img=io.BytesIO()
        Image.effect_noise((1024,1024),60).convert('RGB').save(img,format='PNG')
        picture=[2,'lab.png','data:image/png;base64,'+base64.b64encode(img.getvalue()).decode(),1024,1024]
        data=snapshot()
        data['desks'][0]['panes'][0][0]['draft']['files']=[picture]
        seed(data)
        p,h,d=start()
        a=u.GetParent(d)
        grab(a,'attached')
        submit(d,'attached')
        wait(lambda:'RUNNING' in calls())
        assert 'image' in calls().lower()
        settext(d,'fresh')
        drop(a)
        stop(p,h)
        row=rows()[0][0]
        assert row['draft']['files'] and row['draft']['files'][0][1]=='pic.png'
        p,h,d=start()
        touch('codex')
        time.sleep(.7)
        assert text(d)=='fresh'
        stop(p,h)
        after=rows()[0][0]
        assert not after['spare'] and not after['unsent'] and after['draft']==row['draft']
        return
    stop(p,h)
def relay():
    bg=livehost()
    p,h,d=start()
    if case in ('git','deny'):
        stop(p,h)
        data=snapshot()
        owner=data['desks'][0]['panes'][1][0]
        owner.update(full=False,review=True)
        owner['gemini']['access']='review'
        seed(data)
        p,h,d=start()
    right=edit(p,h,-1)
    assert d!=right
    # 模拟客户端返回目录后，留出后台轮询及窗口通知的时间。不要在加载中误点，也不重发。
    wait(lambda:'agy catalog-ready' in calls())
    time.sleep(.15)
    submit(right,'请让另外两位协作处理 LAB-ORDER')
    first='codex' if case in ('coldcodex','git','deny') else 'agy' if case=='coldgemini' else 'claude'
    wait(lambda:first+' WORK' in calls())
    if case in ('parallel','partial'):wait(lambda:'codex WORK' in calls())
    if case in ('git','deny'):wait(lambda:'HOOK ' in calls())
    time.sleep(.32)
    stop(p,h)
    print('orders',str(orders())[:420],flush=True)
    assert len(orders())==1
    if case=='changed':
        data=snapshot()
        data['desks'][0]['panes'][0][-1]['id']=str(uuid.uuid4())
        seed(data)
    if case=='mixed':
        data=snapshot()
        ordinary=data['desks'][0]['panes'][0][0]
        ordinary['subscription']=dict(host=data['host'],session=912133,turn=1111,base=0,temp=False,stopping=False)
        seed(data)
    if case in ('git','deny'):
        hook=int(calls().split('HOOK ')[1].split()[0])
        popup=wait(lambda:next((x for x,n in windows(hook) if n=='DecklineGitPrompt'),None))
        if case=='git':
            p,h,d=start()
            time.sleep(.75)
            a=u.GetParent(edit(p,h,-1))
            grab(a,'card')
            second=next((win for win,name in windows(p.pid) if name=='DecklineSecond'),h)
            side=next(win for win,name in windows(p.pid,second) if name=='DecklineProjects')
            grab(side,'sidebar')
            u.ShowWindow(popup,6)
            wait(lambda:u.IsIconic(popup))
            click(a,340,820)
            assert not u.IsIconic(popup)
            stop(p,h)
        close(popup)
        wait(lambda:'denied' in calls())
        assert 'unexpected git' not in calls()
    if case!='during' and case!='incomplete':
        touch(first)
        wait(lambda:first+' DONE' in calls())
        if case not in ('deny','git'):wait(lambda:list((wb/'Orders').glob('*.bin')))
    if case=='cold':
        proof=next((wb/'Orders').glob('*.bin'))
        saved=desk.read_bytes(),proof.read_bytes()
    if case=='tamper':
        file=next((wb/'Orders').glob('*.bin'))
        raw=file.read_bytes()
        file.write_bytes(raw[:-7])
    if case in ('cold','incomplete','coldcodex','coldgemini','tamper'):
        bg.terminate()
        bg.wait(2)
    p,h,d=start()
    if case=='changed':
        time.sleep(1.1)
        grab(u.GetParent(edit(p,h,-1)),'red')
        stop(p,h)
        assert not result()['delivered'] and 'REPORT' not in calls()
        assert '成员或轮次已变' in str(rows())
        return
    if case=='deny':
        time.sleep(1.3)
        stop(p,h)
        assert orders()[0]['paused'] and orders()[0]['git'] and 'claude WORK' not in calls()
        return
    if case=='during':touch(first)
    if case in ('incomplete','tamper'):
        time.sleep(1.2)
        grab(u.GetParent(edit(p,h,-1)),'red')
        stop(p,h)
        assert not result()['delivered'] and not orders() and 'REPORT' not in calls()
        assert '未核实' in str(rows()) or 'unverified' in str(rows())
        return
    if case=='partial':
        time.sleep(.75)
        stop(p,h)
        assert orders()[0]['branches'][0]=='RESULT-claude'
        p,h,d=start()
    if case in ('parallel','chain','partial'):
        wait(lambda:'codex WORK' in calls())
        assert 'REPORT' not in calls()
        if case=='chain':assert 'RESULT-claude' in calls().split('codex WORK')[1]
        touch('codex')
    report()
    stop(p,h)
    r=result()
    assert r['delivered'] and r['summary']=='SUMMARY-OK'
    assert all(a[-1]=='RESULT-'+a[2].lower() for a in r['answers'])
    assert calls().count(first+' WORK')==1
    if case in ('parallel','chain','partial'):assert calls().count('codex WORK')==1
    if case=='cold':
        # 即使把旧现场和完整回执一起恢复，原任务的汇总也只能进入代理一次。
        desk.write_bytes(saved[0])
        proof.write_bytes(saved[1])
        p,h,d=start()
        time.sleep(1.6)
        stop(p,h)
        assert calls().count('REPORT')==1 and calls().count('claude WORK')==1
def reboot():
    """断电和关机后重开，再误开旧版、换回新版，会话都要在。

    LAB_OLD 指向旧版的编译目录时用真的旧版，否则照旧版的做法改文件：读不懂的存档挪成 desk.damaged，另起一份空白的。
    """
    def titles():return [v['title'] for d in snapshot()['desks'] for pane in d['panes'] for v in pane if v and v.get('title')]
    def drafts():return [v['draft']['text'] for d in snapshot()['desks'] for pane in d['panes'] for v in pane if v and v['draft']['text']]
    def typing(h,s):
        # 逐字敲入。直接换掉输入框文字时，工作台收不到内容变化的通知。
        u.SendMessageW(h,0xB1,0,-1)
        for ch in s:u.SendMessageW(h,0x102,ord(ch),0)
    def poweroff():
        for q in procs:
            if q.poll() is None:
                q.terminate()
                q.wait(3)
    livehost()
    p,h,d=start()
    initial_config()
    submit(d,'断电前聊的会话')
    wait(lambda:'codex RUNNING' in calls())
    touch('codex')
    wait(desk.exists,14)
    wait(lambda:'断电前聊的会话' in titles(),14)
    time.sleep(2)
    before=snapshot()
    poweroff()

    # 正常关机：系统先问能不能关，再通知结束。前一刻刚打的字也要存下来。
    livehost()
    p,h,d=start()
    typing(d,'关机前一刻写的草稿')
    assert u.SendMessageW(h,0x11,0,0)==1
    u.PostMessageW(h,0x16,1,0)
    assert p.wait(5)==0
    assert '关机前一刻写的草稿' in drafts()
    poweroff()

    livehost()
    p,h,d=start()
    assert text(d)=='关机前一刻写的草稿'
    time.sleep(1)
    grab(h,'after-power-off')
    typing(d,'断电后写的草稿')
    wait(lambda:'断电后写的草稿' in drafts(),14)
    assert '断电前聊的会话' in titles()
    known=lambda:[v['id'] for pane in rows() for v in pane if v and v['id']]
    ids=known()
    assert ids and ids==[v['id'] for pane in before['desks'][0]['panes'] for v in pane if v and v['id']]
    poweroff()

    aside=desk.with_suffix('.damaged')
    old=os.environ.get('LAB_OLD')
    if old:
        old=pathlib.Path(old)
        procs.append(Process(old/host.name))
        time.sleep(.3)
        p,h,d=start(old/ui.name)
        typing(d,'误开旧版时写的草稿')
        time.sleep(.5)
        grab(h,'old-build')
        # 旧版关闭时会报错退出，只看它写下的文件。
        u.SendMessageW(h,16,1,0)
        p.wait(12)
        poweroff()
        assert aside.exists() and '误开旧版时写的草稿' in drafts()
    else:
        home=snapshot()['desks'][0]['dir']
        desk.rename(aside)
        seed({'format':2,'selected':home,'desks':[{'dir':home,'panes':[[{'number':1,'current':True,'draft':{'text':'误开旧版时写的草稿','files':[]}}],[]]}]})
    assert '断电前聊的会话' not in titles()

    livehost()
    p,h,d=start()
    wait(desk.with_suffix('.rejoined').exists,14)
    grab(h,'rejoined')
    assert not aside.exists()
    assert known()==ids,(known(),ids)
    assert titles().count('断电前聊的会话')==1
    assert {'断电后写的草稿','误开旧版时写的草稿'}<=set(drafts()),drafts()
    numbers=[v['number'] for pane in rows() for v in pane if v]
    assert len(set(numbers))==len(numbers),numbers
    stop(p,h)
    p,h,d=start()
    time.sleep(1)
    assert known()==ids and len(list(wb.glob('*.rejoined')))==1
    stop(p,h)
def late_host():
    # 主窗口已经画过首屏时再接入后台。配置就绪后必须能直接发送，不能要求手动刷新。
    isolated=root/ui.name
    shutil.copy(ui,isolated)
    p,h,d=start(isolated)
    # 侧栏自己查额度不经过后台，不算。
    assert not [line for line in calls().splitlines() if 'CONTROL' not in line]
    gemini=case.endswith('agy')
    if gemini:d=edit(p,h,-1)
    settext(d,'保留首次草稿')
    probe='agy models' if gemini else 'config/read'
    # 连上后台以后，会话自己读一次配置，侧栏查 Codex 额度也会读一次。restart 卡在第一次，后一次还没轮到。
    once=1 if gemini or case=='restart' else 2
    bg=livehost()
    wait(lambda:probe in calls(),5)
    if case in ('restart','restartagy'):
        # 先点一次发送，再重启后台，已保留的草稿不能在配置恢复后自行发出。
        u.SendMessageW(u.GetParent(d),0x8004,0,0)
        time.sleep(.2)
        assert text(d)=='保留首次草稿'
        grab(u.GetParent(d),'pending')
    if case=='quota':wait(lambda:'account/rateLimits/read' in calls())
    if case=='restarthalf':
        wait(lambda:'account/rateLimits/read' in calls())
        time.sleep(.45)
        assert calls().count(probe)==once,'同一个后台不能循环查询'
    if case.startswith('restart'):
        bg.terminate()
        bg.wait(3)
        touch('config-ready')
        bg=livehost()
        wait(lambda:calls().count(probe)>once,7)
    time.sleep(.6)
    print('加载配置次数',calls().count(probe),'草稿保留',text(d)=='保留首次草稿')
    assert text(d)=='保留首次草稿'
    assert 'turn/start' not in calls() and 'session/prompt' not in calls()
    submit(d,'不要派单，仅回复本次配置测试')
    who='agy' if gemini else 'codex'
    wait(lambda:who+' WORK' in calls())
    touch(who)
    wait(lambda:who+' DONE' in calls())
    assert calls().count(who+' WORK')==1
    assert calls().count(probe)==once+case.startswith('restart'),calls()
    stop(p,h)

def adjust():
    # 在发起人交接前关窗。分别模拟已确认追加、重连后才收到拒绝，附件本身不能放宽范围。
    bg=livehost()
    p,h,d=start()
    a=u.GetParent(d)
    initial_config()
    submit(d,'请让 Gemini 核对 LAB-ADJUST')
    wait(lambda:'RUNNING' in calls())
    time.sleep(.3)
    width,height=client(a)
    click(a,width-198,height-136)
    drop(a,document=True)
    adjustment='只读调查，不要修改' if case.startswith('restrict') else '不用派单了，直接回答'
    submit(d,adjustment)
    wait(lambda:'STEER' in calls())
    time.sleep(.4)
    stop(p,h)
    assert rows()[0][0]['subscription']
    p,h,d=start()
    touch('codex')
    wait(lambda:'codex DONE' in calls())
    if case.startswith('restrict'):wait(lambda:'agy WORK' in calls())
    time.sleep(.9)
    stop(p,h)
    assert calls().count('STEER')==1
    if case.endswith('late'):
        saved=rows()[0][0]['spare']
        assert len(saved)==1 and saved[0]['text']==adjustment and saved[0]['files'][0][1]=='example.txt'
    if case.startswith('withdraw'):
        assert 'agy WORK' not in calls() and not orders()
    else:
        peers=[r for r in rows()[1] if r.get('subscription')]
        assert len(peers)==1 and peers[0]['gemini']['access']=='read' and not peers[0]['full']
    assert bg.poll() is None

def taskbar():
    # 读取测试主窗交给任务栏的图标，弹窗自行消失后仍应保持红色。私有桌面不操作真实 Explorer。
    wb.mkdir(parents=True,exist_ok=True)
    prefs('silent|1\n')
    bg=livehost()
    p,h,d=start()
    initial_config()
    def icon():return u.SendMessageW(h,0x7f,1,0)
    def popup():return any(n=='DecklineNotice' for _,n in windows(p.pid))
    def reds(label):
        im=grab(h,label,icon=icon())
        return sum(r>160 and g<110 and b<115 for r,g,b in struct.iter_unpack('BBB',im.tobytes()))
    before=icon()
    submit(d,'不要派单，仅回复测试')
    wait(lambda:'codex WORK' in calls())
    touch('codex')
    wait(lambda:'codex DONE' in calls())
    wait(lambda:icon() and icon()!=before)
    marked=icon()
    red=reds('new')
    wait(popup,6)
    wait(lambda:not popup(),10)
    assert icon()==marked and reds('after')==red
    click(u.GetParent(d),405,355)
    wait(lambda:icon() and icon()!=marked)
    normal=reds('read')
    print('图标红色像素',red,'已查看',normal)
    assert red>normal+30 and bg.poll() is None
    stop(p,h)

def scroll():
    bg=livehost()
    p,h,d=start()
    a=u.GetParent(d)
    width,height=client(a)
    def wheel(ticks):
        pos=w.POINT(width//2,350)
        u.ClientToScreen(a,c.byref(pos))
        u.SendMessageW(a,0x20a,(ticks*120)<<16,((pos.y&65535)<<16)|(pos.x&65535))
    def drag(y1,y2):
        for m,button,y in [(513,1,y1),(512,1,y2),(514,0,y2)]:
            u.SendMessageW(a,m,button,(y<<16)+width-6)
    def view(name):
        time.sleep(.3)
        return grab(a,name).crop((275,124,width-60,height//2))
    def wave(n):
        if n:touch('wave'+str(n))
        wait(lambda:'WAVE '+str(n) in calls(),10)
        return view('wave'+str(n))
    initial_config()
    submit(d,'只输出测试行')
    bottom=wave(0)
    wheel(4)
    up=view('wheel')
    assert ImageChops.difference(bottom,up).getbbox(),'滚轮没有离开底部'
    assert not ImageChops.difference(up,wave(1)).getbbox(),'流式更新改变了滚轮位置'
    drag(425,190)
    middle=view('drag')
    assert ImageChops.difference(up,middle).getbbox(),'拖动没有改变阅读位置'
    assert not ImageChops.difference(middle,wave(2)).getbbox(),'流式更新拉回了拖动位置'
    wheel(-2)
    down=view('down')
    assert ImageChops.difference(middle,down).getbbox()
    assert not ImageChops.difference(down,wave(3)).getbbox(),'向下滚动越过了预期位置'
    drag(380,height-90)
    tail=view('tail')
    assert ImageChops.difference(down,tail).getbbox()
    assert ImageChops.difference(tail,wave(4)).getbbox(),'主动拖到底后没有恢复跟随'
    touch('codex')
    wait(lambda:'codex DONE' in calls())
    time.sleep(.6)
    stop(p,h)
    assert calls().count('turn/start')==1 and bg.poll() is None

def sample():
    """一个有改动的临时仓库，底稿只放进暂存区。"""
    proj=root/'work'
    (proj/'src').mkdir(parents=True)
    source=[f'fn line_{i}() {{ println!("{i}"); }}' for i in range(60)]
    (proj/'src/main.rs').write_text('\n'.join(source)+'\n')
    (proj/'readme.md').write_text('# demo\n')
    for args in (['init','-q','-b','main'],['add','.']):subprocess.run([tool,'-C',str(proj),*args],check=True,capture_output=True)
    source[10]='fn line_10() { println!("changed"); }'
    source.insert(30,'pub fn added(pane:&mut Pane,width:f32)->Result<Option<u32>> { let total=pane.items.iter().map(|v|v.width).sum::<f32>(); Ok((total>MAX_WIDTH).then_some(0x1f)) } // 超宽时返回多出来的列数')
    (proj/'src/main.rs').write_text('\n'.join(source)+'\n',encoding='utf8')
    (proj/'new.txt').write_text('hello\nworld\n')
    os.chdir(proj)
def child(p,h,name):return next((hw for hw,n in windows(p.pid,h) if n==name),None)
def header(a):
    """标签行几个按钮的位置：聊天、CLI、单人、团队、查找、更多。不到 600 宽或两栏放不进一行时按钮换到第二行，「聊天 | CLI」在最左。"""
    width,_=client(a)
    tools=width-68
    if width<600:return dict(chat=(39,54),cli=(85,54),solo=(139,54),team=(185,54),search=(tools+14,54),more=(tools+46,54))
    view=tools-106
    return dict(chat=(view+23,18),cli=(view+69,18),solo=(view-77,18),team=(view-31,18),search=(tools+14,18),more=(tools+46,18))
def dismiss(p,h):
    menu=child(p,h,'DecklineProjectMenu') or child(p,h,'DecklineLayouts')
    if menu:u.SendMessageW(menu,0x100,27,0)
    time.sleep(.2)
def field(p,parent):
    """父窗口里最高的那个输入框。"""
    found=[]
    for hw,n in windows(p.pid,parent):
        if n.lower()=='edit':found.append((client(hw)[1],hw))
    return max(found)[1] if found else None
def titlebar(p,h,name):
    """标题栏右侧的按钮：设置、全部会话、布局、改动、侧边栏。点在按钮中间。"""
    bar=child(p,h,'DecklineTitle')
    wide=34 if client(bar)[0]<760 else 88 if os.environ.get('LAB_LANGUAGE')=='en' else 70
    x=client(bar)[0]-138-52-dict(settings=17,chats=51,layout=85,changes=102+wide//2,sidebar=102+wide+17)[name]
    click(bar,x,17)
TABS=('start','look','layout','general','roles','prompts','skills','hooks','context','about')
def settings(p):
    """设置是主窗口上面的独立窗口。"""
    return next((hw for hw,n in windows(p.pid) if n=='DecklineSkillCenter'),None)
def settings_tab(m,at,to):
    """设置页里按 Tab 键换标签，返回换到的那个。"""
    for _ in range((TABS.index(to)-TABS.index(at))%len(TABS)):u.PostMessageW(m,0x100,9,1);time.sleep(.12)
    time.sleep(.4)
    return to
def columns(p,h):
    """现在看得见的会话栏，从左到右。"""
    found=[]
    for hw,n in windows(p.pid,h):
        if n=='DecklineWorkbenchPane':
            r=w.RECT();u.GetWindowRect(hw,c.byref(r));found.append((r.left,hw))
    return [hw for _,hw in sorted(found)]
def drag(h,start,path,release=True):
    """按住拖一段。path 是相对起点的位移，窗口跟着移动时按屏幕坐标换算。"""
    x,y=map(int,start)
    base=w.POINT(x,y);u.ClientToScreen(h,c.byref(base))
    u.SendMessageW(h,513,1,(y<<16)+x)
    for dx,dy in path:
        pt=w.POINT(base.x+dx,base.y+dy);u.ScreenToClient(h,c.byref(pt))
        at=((pt.y&0xffff)<<16)|(pt.x&0xffff)
        u.SendMessageW(h,512,1,at);time.sleep(.02)
    if release:u.SendMessageW(h,514,0,at);time.sleep(.4)
    return at
def checker(p,h):
    wrong=[]
    def check(name,ok):
        print('ok  ' if ok else 'BAD ',name,flush=True)
        if not ok:wrong.append(name);grab(h,'bad-'+str(len(wrong)))
    return check,wrong
def difftool(m,name,zen=False):
    """点改动栏工具行上的按钮。从右往左排，和程序里同一套宽度。"""
    width,_=client(m);right=width-6
    for key,size,show,gap in (('close',30,True,0),('refresh',30,True,2),('zoom',48,True,2),('chat',78,zen and width>=520,4),('wrap',46,width>=500,4),
        ('split',46,zen and width>=640,12),('unified',46,zen and width>=640,1),('tree',46,zen and width>=720,14),('files',32,width>=400,8),('find',32,width>=400,2)):
        if not show:continue
        right-=size+gap
        if key==name:return click(m,right+size//2,20)
    raise AssertionError('改动栏现在没有这个按钮：'+name)
def split():
    """单人会话：拖标签分两栏、拖中间条、拖回一栏。"""
    sample()
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    initial_config();time.sleep(.8)
    touch('codex')
    # 放宽窗口，两栏和改动栏都放得下，中间条才有地方拖。
    u.SetWindowPos(h,0,0,0,1860,900,0x16);time.sleep(.5)
    submit(d,'FIRST-CHAT');wait(lambda:'codex DONE' in calls());time.sleep(.5)
    submit(d,'/new');submit(d,'SECOND-CHAT');wait(lambda:calls().count('codex DONE')==2);time.sleep(.5)
    a=columns(p,h)[0]
    wide=client(a)[0]
    check('先是一栏',len(columns(p,h))==1);grab(h,'01-one')
    # 拖到右边三分之一处，先看提示再松手
    drag(a,(60,18),[(30,20),(200,200),(wide-160,300)],False);time.sleep(.1);grab(h,'02-aim')
    u.SendMessageW(a,514,0,(318<<16)|(wide-100));time.sleep(.5);grab(h,'03-split')
    two=columns(p,h);check('拖标签分成两栏',len(two)==2)
    bar=child(p,h,'DecklineDivider');check('中间有拖动条',bar and client(bar)[0]>=8)
    def pull(name):
        before,other=[client(x)[0] for x in columns(p,h)]
        drag(bar,(4,300),[(i*10,0) for i in range(1,13)]);now=client(columns(p,h)[0])[0]
        drag(bar,(4,300),[(-i*10,0) for i in range(1,45)]);back=client(columns(p,h)[0])[0]
        check(name+f' {before}→{now}→{back}',abs(now-min(before+120,before+other-340))<3 and back==340 and now-before>60)
        grab(h,'narrow-%d'%len(columns(p,h))+('-chat' if name.endswith('聊天之间能拖') else '-cli' if name.startswith('CLI') else '-mix'))
        # 双击回到对半，再看整条上下都点得到拖动条
        u.SendMessageW(bar,515,1,(300<<16)+4);time.sleep(.3)
        even=[client(x)[0] for x in columns(p,h)];check(name+' 双击回到对半',abs(even[0]-even[1])<3)
        r=w.RECT();u.GetWindowRect(bar,c.byref(r));top=w.POINT(r.left+5,r.top);u.ScreenToClient(h,c.byref(top))
        check(name+' 整条都点得到',all(u.ChildWindowFromPointEx(h,w.POINT(top.x+dx,top.y+y),1)==bar for dx in (-4,0,3) for y in range(20,r.bottom-r.top-20,60)))
    pull('聊天和聊天之间能拖')
    left,right=columns(p,h)
    # 点哪一栏，哪一栏的发送按钮就是强调色，另一栏退成普通按钮
    def lit(name):
        im=grab(h,name);out=[]
        for pane in columns(p,h):
            wide,tall=client(pane);at=w.POINT(wide-36,tall-94);u.ClientToScreen(pane,c.byref(at));u.ScreenToClient(h,c.byref(at))
            rgb=im.getpixel((at.x,at.y));out.append(max(rgb)-min(rgb)>80)
        return out
    for pane,want in ((left,[True,False]),(right,[False,True]),(left,[True,False])):
        click(pane,200,300);time.sleep(.3);now=lit('send-'+('left' if want[0] else 'right'));check(f'只有正在用的一栏发送按钮是强调色 {now}',now==want)
    click(right,*narrow(right)['cli']);wait(lambda:calls().count('CLI-READY')==1,10);time.sleep(.6);grab(h,'04-chat-cli')
    pull('聊天和 CLI 之间能拖')
    click(left,*narrow(left,24)['cli']);wait(lambda:calls().count('CLI-READY')==2,10);time.sleep(.6);grab(h,'05-cli-cli')
    pull('CLI 和 CLI 之间能拖')
    side=child(p,h,'DecklineProjects');old=client(side)[0]
    drag(left,(3,300),[(i*6,0) for i in range(1,11)]);check('CLI 旁边也能拖侧边栏',client(side)[0]-old in range(50,70))
    for x,back in ((left,24),(right,0)):click(x,*narrow(x,back)['chat'])
    time.sleep(.4)
    # 把右边的标签拖回左边，右栏空了就合回一栏
    left,right=columns(p,h)
    drag(right,(60,18),[(-40,40),(-300,200),(-500,300)]);time.sleep(.5);grab(h,'06-merged')
    check('拖走最后一个标签合回一栏',len(columns(p,h))==1)
    stop(p,h)
    assert not wrong,wrong
def library():
    """假的用户目录：三家各有技能，Claude 那份在 git 里，有写了原因的更新也有自动同步。"""
    def write(path,text):
        f=root/path;f.parent.mkdir(parents=True,exist_ok=True);f.write_text(text,encoding='utf8')
    def skill(name,about,body='正文'):return f'---\nname: {name}\ndescription: {about}\n---\n{body}\n'
    def git(*args,at='2026-12-01T10:00:00'):subprocess.run([tool,'-C',str(root/'.claude'),'-c','user.name=lab','-c','user.email=lab@example.invalid',*args],check=True,capture_output=True,env=dict(os.environ,GIT_AUTHOR_DATE=at,GIT_COMMITTER_DATE=at))
    for i in range(24):write(f'.claude/skills/note-{i:02}/SKILL.md',skill(f'note-{i:02}','第 %d 份笔记，写着一段比较长的介绍，看列表放不下时怎么截断'%i))
    write('.claude/skills/review/SKILL.md',skill('review','审查当前改动，找出实际问题并给出位置'))
    write('.claude/skills/collab/SKILL.md',skill('collab','三家协作的分工'))
    write('.claude/settings.json',json.dumps(dict(model='opus',effortLevel='medium',skillOverrides={'note-03':'off','note-04':'user-invocable-only'},
        hooks=dict(PreToolUse=[dict(matcher='Bash|PowerShell',hooks=[dict(type='command',command='cmd /d /c %USERPROFILE%/.claude/hooks/guard.cmd')])],Stop=[dict(hooks=[dict(type='command',command='cmd /d /c %USERPROFILE%/.claude/hooks/gone.cmd')])]))))
    write('.claude/hooks/guard.cmd','')
    write('.gemini/config/hooks.json',json.dumps(dict(guard=dict(PreToolUse=[dict(matcher='run_command',hooks=[dict(type='command',command='cmd /c exit 0')])]))))
    git('init','-q','-b','main');git('add','.');git('commit','-qm','skills: 第一版')
    write('.claude/skills/review/SKILL.md',skill('review','审查当前改动，找出实际问题并给出位置','先跑测试再看代码\n每条写明触发步骤'))
    git('commit','-qam','review: 要求先跑测试\n\n上次只看代码漏了一个运行时才出现的错误。',at='2026-12-05T09:00:00')
    write('.claude/skills/review/SKILL.md',skill('review','审查当前改动，找出实际问题并给出位置','先跑测试再看代码\n每条写明触发步骤和影响'))
    git('commit','-qam','auto sync LAB 2026-12-06',at='2026-12-06T09:00:00')
    write('.agents/skills/review/SKILL.md',skill('review','入口','先读 ~/.claude/skills/review/SKILL.md 并照做。'))
    write('.codex/skills/draw/SKILL.md',skill('draw','画示意图'))
    write('.gemini/config/skills/search/SKILL.md',skill('search','查资料并附出处'))
    write('.gemini/config/rules/role.md','# 角色\n先查再写。\n')
    write('.codex/AGENTS.md','# 规则\n用简体中文回答。\n')
    write('work/.agents/skills/build/SKILL.md',skill('build','这个项目怎么编译'))
def skills():
    """设置窗口：每一页都看一遍，技能能筛选、搜索、看详情和更新记录，宽窗窄窗各看一遍。"""
    sample()
    if real:os.chdir(os.environ.get('LAB_DIR',here.parents[1]))
    else:library()
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    page=lambda:settings(p)
    pane=u.GetParent(d)
    u.SetWindowPos(h,0,0,0,1500,940,0x16);time.sleep(.6)
    titlebar(p,h,'settings');m=wait(page);time.sleep(1.6)
    check('设置是单独的窗口，会话还在原处',u.IsWindowVisible(pane) and u.GetAncestor(m,2)==m)
    at=['start']
    def tab(name):at[0]=settings_tab(m,at[0],name)
    for name in ('start','look','layout','general','prompts','hooks','about'):tab(name);time.sleep(.3);grab(m,'00-'+name)
    tab('skills');time.sleep(18 if real else 1.6);grab(m,'01-skills')
    def size(wide,name,high=780):u.SetWindowPos(m,0,0,0,wide,high,0x16);time.sleep(.5);grab(m,name)
    if real:
        for t,name in (('roles','02-roles'),('context','03-context')):tab(t);grab(m,name)
        for wide in (1300,900,660):
            for t in ('start','roles','skills','hooks','context'):tab(t);size(wide,'04-%s-%d'%(t,wide))
        stop(p,h);return
    asked=calls()
    check('三家都问过',all(s in asked for s in ('CONTROL get_context_usage','skills/list','session/new')))
    # 搜索只留下对得上的，再点中它看更新记录
    box=next(hw for hw,n in windows(p.pid,m) if n.lower()=='edit' and u.IsWindowVisible(hw))
    settext(box,'review');time.sleep(.5);grab(m,'02-search')
    size(1500,'03-detail',1200)
    # 从下往上点更新记录，改了什么在它下面展开
    width,height=client(m)
    # 展开后有绿色的新增行，悬停不会带来绿色。
    green=lambda:sum(n for n,(r,g,b) in grab(m,'03-diff').getcolors(1<<24) if g>r+30 and g>b+30)
    before=green()
    for y in range(height-30,height//2,-14):
        click(m,width-160,y);time.sleep(.45)
        if green()>before+60:break
    check('点更新记录，在下面展开那一次的改动',green()>before+60)
    # 上下键能换技能
    u.PostMessageW(m,0x100,40,1);time.sleep(.4);grab(m,'04-next')
    u.SetWindowPos(m,0,0,0,1080,780,0x16)
    for t,name in (('roles','05-roles'),('context','06-context')):tab(t);grab(m,name)
    tab('roles')
    settext(next(hw for hw,n in windows(p.pid,m) if n.lower()=='edit' and u.IsWindowVisible(hw)),'只改 src 目录')
    tab('skills')
    saved=json.loads((root/'Deckline/Workbench/Team/分工.json').read_text(encoding='utf8'))
    check('补充要求存下来了',saved['codex']['note']=='只改 src 目录')
    settext(box,'');time.sleep(.3)
    for wide in (1300,900,660):size(wide,'07-skills-%d'%wide)
    for t in TABS:
        if t!='skills':tab(t);size(660,'08-%s-660'%t,520)
    # 按 Esc 只关设置，会话一直都在
    u.PostMessageW(m,0x100,27,1);time.sleep(.6)
    check('Esc 关掉设置',not page() and u.IsWindowVisible(pane));grab(h,'10-back')
    titlebar(p,h,'settings');wait(page);titlebar(p,h,'settings');time.sleep(.4)
    check('再点一次按钮也能关掉',not page())
    stop(p,h)
    assert not wrong,wrong
def finder():
    """全部会话：开着的、停在 CLI 里还没答完的、关掉的都在一张单子里，能搜能跳，宽窗窄窗各看一遍。"""
    sample()
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    a=u.GetParent(d)
    wait(lambda:'CONTROL initialize' in calls());time.sleep(1)
    pop=lambda:child(p,h,'DecklineFinder')
    def shown():
        if not pop():titlebar(p,h,'chats')
        m=wait(pop);time.sleep(.5);return m
    touch('claude')
    for i,said in enumerate(('登录页偶尔闪退，查一下是不是会话过期以后又跳了一次，顺便看看日志里有没有别的线索','把设置窗口改成独立窗口，保留原来的快捷键','第三条：发版说明写短一点')):
        if i:submit(edit(p,a),'/new');time.sleep(1.1)
        submit(edit(p,a),said);wait(lambda:calls().count('claude DONE')==i+1);time.sleep(.5)
    submit(edit(p,a),'再短一点，三句话以内');wait(lambda:calls().count('claude DONE')==4);time.sleep(.5)
    grab(h,'01-tabs')
    m=shown();grab(h,'02-open')
    check('弹出来就能打字',field(p,m))
    # 往下一条，回车就过去
    u.PostMessageW(m,0x100,13,0);time.sleep(.6);check('回车过去，弹层收起',not pop());grab(h,'03-went')
    m=shown();settext(field(p,m),'闪退');time.sleep(.6);grab(h,'04-search')
    settext(field(p,m),'RESULT-claude');time.sleep(1);grab(h,'05-body')
    settext(field(p,m),'没有这样的会话');time.sleep(1);grab(h,'06-none')
    u.PostMessageW(m,0x100,27,0);time.sleep(.4);check('Esc 收起',not pop())
    # 关掉一条，再从这里打开
    width,_=client(a);n=len(rows()[0]) if desk.exists() else 0
    for wide,high in ((1000,700),(640,560),(1860,1000)):
        u.SetWindowPos(h,0,0,0,wide,high,0x16);time.sleep(.6);shown();grab(h,'07-%d'%wide)
        # 真的点击要过消息循环，弹层在那里先收起自己。
        bar=child(p,h,'DecklineTitle');at=(17<<16)+client(bar)[0]-138-52-51
        for m,b in ((513,1),(514,0)):u.PostMessageW(bar,m,b,at)
        time.sleep(.5);check('再点一次按钮收起 %d'%wide,not pop())
    stop(p,h)
    assert not wrong,wrong
def projects():
    """几个项目来回切、关掉再开，都回到原来那条会话；第一次打开的项目按「新项目先开」来。"""
    folders={name:root/name for name in ('notes','shop','tools')}
    for f in folders.values():
        f.mkdir();(f/'README.md').write_text('# '+f.name+'\n')
        subprocess.run([tool,'-C',str(f),'init','-q','-b','main'],check=True,capture_output=True)
    file=wb/'projects.txt'
    file.write_text(file.read_text(encoding='utf8')+'roots|2\n'+''.join(f'root|{f}\n' for f in folders.values())+'new_project|Codex,Claude\n',encoding='utf8')
    os.chdir(folders['shop'])
    livehost()
    p,h,d=start()
    u.SetWindowPos(h,0,0,0,1500,820,0x16)
    check,wrong=checker(p,h)
    def go(name):
        click(child(p,h,'DecklineProjects'),64,138+36*list(folders).index(name));time.sleep(.9)
    def strip(name):
        """主对话那一栏的标签行：有几条、哪条在前面都在上面。"""
        grab(h,name);return grab(columns(p,h)[0],name+'-main').crop((0,0,500,36)).tobytes()
    def chats(name):
        """这个项目存下的会话，空白的不算。"""
        return [v['title'] for x in snapshot()['desks'] if pathlib.Path(x['dir']).name==name for pane in x['panes'] for v in pane if v and v['title']]
    initial_config();time.sleep(1)
    # 先在 shop 里跟 Codex 聊一句，点一下空着的队友栏再走。
    submit(d,'帮 shop 写个价格表');wait(lambda:'codex RUNNING' in calls());touch('codex');time.sleep(1.5)
    main,mate=columns(p,h)
    width,height=client(mate);click(main,300,480);click(mate,width//2,height-60)
    shop=strip('01-shop')
    go('notes');fresh=strip('02-notes')
    main=columns(p,h)[0];click(main,330,18);time.sleep(1)
    submit(edit(p,main),'给 notes 起个标题');wait(lambda:'claude WORK' in calls(),10);touch('claude');time.sleep(1.5);click(main,300,480)
    notes=strip('03-notes-claude')
    go('shop');check('回到 shop 还是原来那条',strip('04-shop-back')==shop)
    go('notes');check('回到 notes 还是原来那条',strip('05-notes-back')==notes)
    wait(lambda:chats('shop')==['帮 shop 写个价格表'] and chats('notes')==['给 notes 起个标题'],14)
    stop(p,h)
    p,h,d=start();u.SetWindowPos(h,0,0,0,1500,820,0x16);time.sleep(1.5)
    check('重开停在 notes 那条',strip('06-restart')==notes)
    go('shop');check('重开后点 shop 还是原来那条',strip('07-restart-shop')==shop)
    go('notes');check('重开后再回 notes',strip('08-restart-notes')==notes)
    # 设置里加上 Gemini、去掉 Codex，再打开没去过的项目。
    titlebar(p,h,'settings');m=wait(lambda:settings(p));time.sleep(.6)
    settings_tab(m,'start','general');grab(m,'09-general')
    click(m,488,109);click(m,420,109);grab(m,'10-chosen')
    wait(lambda:'new_project|Claude,Gemini' in file.read_text(encoding='utf8'))
    u.PostMessageW(m,0x100,27,0);time.sleep(.4)
    seen=calls().count('claude WORK')
    go('tools');strip('11-tools');main=columns(p,h)[0]
    submit(edit(p,main),'给 tools 写个说明');wait(lambda:calls().count('claude WORK')>seen,10);time.sleep(1.2)
    check('后面那条没点到就没启动','agy catalog-ready' not in calls())
    click(main,330,18);wait(lambda:'agy catalog-ready' in calls(),10);time.sleep(.6);strip('12-tools-second')
    # 把 shop 的标签全关掉再走开，重开后点它：一条空白的，不另开一套，写明旧的在哪。
    go('shop');main=columns(p,h)[0]
    for x in (260,272):click(main,x,18);time.sleep(.5)
    go('notes');wait(lambda:not chats('shop'),14)
    stop(p,h)
    p,h,d=start();u.SetWindowPos(h,0,0,0,1500,820,0x16);time.sleep(1.5)
    go('shop');strip('13-shop-closed')
    stop(p,h)
    assert not wrong,wrong
def mates():
    """主对话在聊天里派活，两位队友在各自的 CLI 里做：任务书放进输入框、答完自动交回、主对话汇总。"""
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    wait(lambda:'claude CONTROL initialize' in calls());time.sleep(.6)
    main,mate=columns(p,h);grab(h,'01-board')
    submit(edit(p,main),'请让另外两位协作处理 LAB-ORDER')
    wait(lambda:'agy CLI-TASK' in calls(),15);time.sleep(.8);grab(h,'02-working')
    check('没有另外走聊天','agy WORK' not in calls())
    touch('mate-agy');wait(lambda:'agy CLI-DONE' in calls())
    wait(lambda:'codex CLI-TASK' in calls(),15);time.sleep(.8);grab(h,'03-second')
    touch('mate-codex');report();grab(h,'04-done')
    told=calls().split('REPORT ')[1]
    check('两份答复都交给主对话','RESULT-gemini' in told and 'RESULT-codex' in told)
    # 做完以后 CLI 还开着，能回到聊天看同一条
    click(mate,*narrow(mate)['chat']);time.sleep(.8);grab(h,'05-chat')
    u.SetWindowPos(h,0,0,0,1000,790,0x16);time.sleep(.6);grab(h,'06-1000')
    stop(p,h)
    r=next(c['relay'] for pane in rows() for c in pane if c and (c.get('relay') or {}).get('history'))['history'][-1];check('重开前已经交接',r['delivered'])
    assert not wrong,wrong
def welcome():
    """第一次用：自动打开「开始使用」，入门技能已经放好。什么都没点就关掉，再开也不再弹。"""
    sample()
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    m=wait(lambda:settings(p));wait(lambda:'account/rateLimits/read' in calls(),5);time.sleep(1.5);grab(m,'01-welcome');grab(h,'02-main')
    team=root/'Deckline/Workbench/Team'
    # 第一次用哪种语言看这台电脑：有中文键盘或 Windows 显示中文就是中文
    names=['write-a-brief','review-independently','merge-findings'] if 'language|en' in (wb/'projects.txt').read_text(encoding='utf8') else ['写任务书','独立复核','合并结论']
    check('入门技能放好了',sorted(f.name for f in (team/'skills').iterdir())==sorted(names))
    stop(p,h)
    p,h,d=start();time.sleep(1);check('第二次打开不再弹',not settings(p))
    stop(p,h)
    assert not wrong,wrong
def narrow(a,back=0):
    """并排两栏时按钮在第二行。最左一栏有返回箭头时「聊天 | CLI」右移 24。"""
    width,_=client(a)
    return dict(chat=(39+back,54),cli=(85+back,54),solo=(139+back,54),team=(185+back,54),swap=(16+92+8+92+8+14,54),fold=(16+92+8+14,54),search=(width-54,54),more=(width-22,54))
def teamwork():
    """团队会话：选好分工就分栏，队友开工出现、做完留到下一轮，主对话能换边、能收起。"""
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    wait(lambda:'claude CONTROL initialize' in calls());time.sleep(.6)
    two=columns(p,h);check('团队会话自动分两栏',len(two)==2);grab(h,'01-board')
    main,mate=two
    check('队友栏没有输入框',edit(p,mate) is None)
    submit(edit(p,main),'请让另外两位协作处理 LAB-ORDER')
    wait(lambda:'agy WORK' in calls());time.sleep(.7);grab(h,'02-working')
    if case=='teampair':wait(lambda:'codex WORK' in calls())
    touch('agy');wait(lambda:'agy DONE' in calls())
    wait(lambda:'codex WORK' in calls(),8);time.sleep(.6);grab(h,'03-second')
    # 换边：主对话到右边，进行中的协作不受影响
    click(main,*narrow(main)['swap']);time.sleep(.4)
    check('主对话换到右边',columns(p,h)==[mate,main]);grab(h,'04-swapped')
    click(mate,*narrow(mate)['fold']);time.sleep(.4)
    check('收起队友栏',columns(p,h)==[main]);grab(h,'05-folded')
    touch('codex');report();grab(h,'06-done')
    stop(p,h)
    r=next(c['relay'] for pane in rows() for c in pane if c and (c.get('relay') or {}).get('history'))['history'][-1];assert r['delivered']
    p,h,d=start();time.sleep(.6)
    now=columns(p,h);check('收起过的，重开后还是收起',len(now)==1);main=now[0]
    click(main,387,18);time.sleep(.6)
    check('点「队友」重新展开',len(columns(p,h))==2);grab(h,'07-reopen')
    stop(p,h)
    assert not wrong,wrong
def talk():
    """拉群讨论：两位各写各的，再一轮轮反驳，中途插话，最后由主对话裁决。"""
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    wait(lambda:'claude CONTROL initialize' in calls());time.sleep(.6)
    main,mate=columns(p,h)
    submit(edit(p,main),'请让另外两位讨论 LAB-ORDER：列表缓存放内存还是放硬盘')
    wait(lambda:'agy TALK1' in calls() and 'codex TALK1' in calls());time.sleep(.6);grab(h,'01-writing')
    touch('agy1');time.sleep(1.2);grab(h,'02-first')
    check('另一位还没写完，不开始反驳','TALK2' not in calls())
    touch('codex1');wait(lambda:'agy TALK2' in calls() and 'codex TALK2' in calls());time.sleep(.5)
    told=[l for l in calls().splitlines() if 'TALK2' in l]
    check('反驳时看得到对方，不重发自己的',all(('立刻落盘' in l)==l.startswith('codex') for l in told))
    submit(edit(p,mate),'重启一天只有一次，丢几秒可以接受');time.sleep(.5);grab(h,'03-said')
    touch('agy2');touch('codex2');wait(lambda:'agy TALK3' in calls() and 'codex TALK3' in calls())
    check('插的话下一轮两位都收到',sum('重启一天只有一次' in l for l in calls().splitlines() if 'TALK3' in l)==2)
    time.sleep(.6);grab(h,'04-third')
    touch('agy3');touch('codex3');wait(lambda:'claude REPORT' in calls());time.sleep(1);grab(h,'05-verdict')
    check('最多三轮','TALK4' not in calls())
    click(mate,16+92+8+23,54);time.sleep(.5);grab(h,'06-each')
    click(mate,16+92+8+69,54);time.sleep(.5);grab(h,'07-group')
    u.SetWindowPos(h,0,0,0,1000,790,0x16);time.sleep(.6);grab(h,'08-1000')
    stop(p,h)
    assert not wrong,wrong
def leadcli():
    """CLI 里的队长：单人时没有队友工具，切成团队后能派单，队友出现在旁边，答复直接回到 CLI。"""
    bg=livehost()
    p,h,d=start()
    check,wrong=checker(p,h)
    wait(lambda:'claude CONTROL initialize' in calls());time.sleep(.6)
    main,mate=columns(p,h)
    click(main,*narrow(main)['cli']);wait(lambda:'CLI-READY LEAD' in calls());time.sleep(.6);grab(h,'01-lead')
    check('分工说明随工具一起给了 CLI','CLI-GUIDE' in calls())
    for ch in 'LAB-GO':u.PostMessageW(main,258,ord(ch),1)
    u.PostMessageW(main,258,13,1)
    wait(lambda:'agy WORK' in calls() and 'codex WORK' in calls());time.sleep(.8);grab(h,'02-working')
    check('任务书原样送到，引号和换行都在',calls().count('LAB-WORK 查清 "引号" 和 换行')==2)
    check('CLI 里看得到队友的进度','CLI-PROGRESS' in calls())
    wait(desk.exists,10);before=[[r['number'] for r in x] for x in rows()]
    wait(lambda:'NESTED' in calls(),10);time.sleep(1.5)
    check('命令里又开一个 Claude，标签没有换',[[r['number'] for r in x] for x in rows()]==before)
    touch('agy');wait(lambda:'agy DONE' in calls());time.sleep(.6);grab(h,'03-first')
    touch('codex');wait(lambda:'CLI-SAVED' in calls());time.sleep(.8);grab(h,'04-done')
    got=next(l for l in calls().splitlines() if 'CLI-GOT' in l)
    check('两份答复都交回 CLI',got.startswith('claude CLI-GOT False') and 'RESULT-gemini' in got and 'RESULT-codex' in got)
    check('没有另外发到聊天里','REPORT' not in calls())
    n=calls().count('CLI-READY')
    click(main,*narrow(main)['solo']);wait(lambda:calls().count('CLI-READY')>n);time.sleep(.6);grab(h,'05-solo')
    check('切成单人，重开的 CLI 里没有队友工具','CLI-READY SOLO' in calls())
    click(main if u.IsWindow(main) else columns(p,h)[0],*narrow(columns(p,h)[0])['team']);time.sleep(1.2);grab(h,'06-team')
    stop(p,h)
    assert not wrong,wrong
def reallead():
    """真的三家：LAB_LEAD 指定谁当队长，在 CLI 里叫另外的人看一个有错的小文件，LAB_ASK=debate 时改成让两位争一个方案，LAB_SAY 自己写要说的话（{file} 换成那个文件）。每 15 秒留一张画面。
    LAB_FACE=chat 时队长留在聊天里，LAB_MATES=cli 时队友在 CLI 里做。后一种要用 LAB_DIR 指一个三家都信任过的仓库目录，新目录会停在信任提示上。"""
    lead=os.environ.get('LAB_LEAD','claude')
    shop=root/'shop';shop.mkdir()
    (shop/'price.py').write_text('def total(items, vip):\n    """items 是 (单价, 数量)，会员打九折。"""\n    s = 0\n    for price, n in items:\n        s += price * n\n    return s * 1.1 if vip else s\n',encoding='utf8')
    (shop/'notes.md').write_text('订单列表一页 400 行，每行单独查一次客户名，一次 3 毫秒，打开一页要 1.3 秒。\n甲：客户名在内存里存 10 分钟，半天做完。乙：一次把这一页的客户名都查出来，一天做完。\n客户改名以后，客服要求马上看到新名字。\n',encoding='utf8')
    # agy 进没去过的目录要先点信任，会记进它的设置，所以它在仓库目录里测。
    os.chdir(os.environ.get('LAB_DIR') or (here.parents[1] if lead=='gemini' else shop))
    chatting=os.environ.get('LAB_FACE')=='chat'
    name=os.path.relpath(shop/'price.py').replace('\\','/')
    if lead=='gemini':(wb/'projects.txt').write_text('theme|warm\nlanguage|zh\ndock|true|true|626|0|0\ncolumns|2\nreview|0\nteam_last|auto\n',encoding='utf8')
    p,h,d=start();time.sleep(12)
    main=columns(p,h)[-1 if lead=='gemini' else 0]
    if lead=='codex':click(main,310,18);time.sleep(1)
    at=lambda name:(header if client(main)[0]>=600 else narrow)(main)[name]
    if lead=='gemini':click(main,*at('team'));time.sleep(2)
    grab(h,'00-start')
    if not chatting:click(main,*at('cli'));time.sleep(14);grab(h,'01-cli')
    others=os.environ.get('LAB_WHO') or {'claude':'Codex 和 Gemini 分头','codex':'Claude ','gemini':'Codex '}[lead]
    ask='让'+others+'看 '+name+' 有没有错，只读，每人三句话以内回答，然后你用一句话总结。'
    if os.environ.get('LAB_ASK')=='debate':ask='让另外两位当面争一争 '+name.replace('price.py','notes.md')+' 里的甲和乙选哪个，每人每轮不超过 150 字，只读，最后你来裁决。'
    ask=os.environ.get('LAB_SAY',ask).replace('{file}',name)
    if chatting:submit(edit(p,main),ask)
    else:
        for ch in ask:u.PostMessageW(main,258,ord(ch),1)
        time.sleep(1);u.PostMessageW(main,258,13,1)
    done=lambda:any((c.get('relay') or {}).get('history') and c['relay']['history'][-1].get('delivered') for pane in rows() for c in pane if c)
    for i in range(int(os.environ.get('LAB_TURNS','14'))):
        time.sleep(15);grab(h,'%02d-wait'%(i+2))
        if done():break
    print('delivered',done(),flush=True)
    time.sleep(20);grab(h,'99-end')
    # 答完以后还开着的进程，用来核对「后台还有任务」报得准不准。
    every=json.loads(subprocess.check_output(['powershell','-NoProfile','-Command','[Console]::OutputEncoding=[Text.Encoding]::UTF8;Get-CimInstance Win32_Process|select ProcessId,ParentProcessId,Name,CommandLine|ConvertTo-Json -Compress'],encoding='utf8'))
    def tree(pid,deep=0):
        for q in every:
            if q['ParentProcessId']==pid and q['ProcessId']!=pid:print('  '*deep,q['ProcessId'],q['Name'],(q['CommandLine'] or '')[:110],flush=True);tree(q['ProcessId'],deep+1)
    tree(p.pid)
    # 真的客户端收尾要几秒，不能按模拟客户端的时限算。
    at=time.time();stop(p,h,False,30);print('closed in',round(time.time()-at,1),flush=True)
def tour():
    """在一栏布局下把聊天、CLI、改动栏和标题栏上的按钮逐个点一遍。"""
    sample()
    bg=livehost()
    p,h,d=start()
    a=u.GetParent(d)
    wrong=[]
    def check(name,ok):
        print('ok  ' if ok else 'BAD ',name,flush=True)
        if not ok:wrong.append(name);grab(h,'bad-'+str(len(wrong)))
    menu=lambda:child(p,h,'DecklineProjectMenu')
    layouts=lambda:child(p,h,'DecklineLayouts')
    panel=lambda:child(p,h,'DecklineChanges')
    side=lambda:child(p,h,'DecklineProjects')
    kept=lambda:json.loads(json.dumps(dict(l.split('|',1) for l in (wb/'projects.txt').read_text(encoding='utf8').splitlines() if '|' in l)))
    column=lambda n:u.GetParent(edit(p,h,n))
    def head(name):click(a,*header(a)[name])
    def diff():titlebar(p,h,'changes')
    def shown(d):return bool(u.IsWindowVisible(d))
    opening='Please go through the code comments' if os.environ.get('LAB_LANGUAGE')=='en' else '请结合下面的代码评论'
    def typed():
        f=root/'cli-input.txt'
        return f.read_text(encoding='utf8') if f.exists() else ''
    def comment(body,save=False):
        """选第一行代码写评论，再点「存下本条」或「全部入草稿」。改动列表有四行。"""
        m=panel()
        width,height=client(m)
        click(m,60,42+26*4+32+24*2+10)
        settext(field(p,m),body)
        time.sleep(.1)
        grab(h,'note-'+body)
        click(m,*((width-210,height-24) if save else (width-84,height-24)))
        time.sleep(.3)
    panes=lambda:len([1 for hw,n in windows(p.pid,h) if n=='DecklineWorkbenchPane'])
    title=child(p,h,'DecklineTitle')
    def layout(row,name):
        titlebar(p,h,'layout')
        click(layouts(),200,50+40*row+18)
        time.sleep(.6)
        grab(h,name)
    initial_config()
    time.sleep(1)
    touch('codex')
    submit(d,'BEFORE-CLI')
    wait(lambda:'codex DONE' in calls())
    time.sleep(.6)
    grab(h,'01-chat')
    if case=='tour':
        check('默认只有一栏',panes()==1)
        check('改动栏默认开着',panel())
        # 标签行
        diff();check('± 改动收起',not panel())
        diff();check('± 改动打开',panel())
        head('search');check('查找打开',len([1 for hw,n in windows(p.pid,a) if n.lower()=='edit'])>=2)
        find=next(hw for hw,n in windows(p.pid,a) if n.lower()=='edit' and u.IsWindowVisible(hw) and client(hw)[1]<30)
        settext(find,'RESULT');time.sleep(.5);grab(h,'01-find-hits');settext(find,'')
        u.SendMessageW(a,0x100,27,0)
        head('more');grab(h,'02-more');head('more')
        # 标题栏
        titlebar(p,h,'layout');check('窗口布局菜单',layouts());grab(h,'03-layouts');dismiss(p,h)
        wide=client(side())[0]
        titlebar(p,h,'sidebar');time.sleep(.3);check('侧边栏收起',not side() or client(side())[0]<wide)
        titlebar(p,h,'sidebar');time.sleep(.3);check('侧边栏展开',side() and client(side())[0]==wide)
        # 改动栏自己的按钮
        m=panel()
        width,height=client(m)
        click(m,120,20);grab(h,'08-source')
        difftool(m,'find');check('改动查找',any(n.lower()=='edit' and client(hw)[1]<30 for hw,n in windows(p.pid,m)));grab(h,'04-find')
        difftool(m,'files');grab(h,'05-files')
        difftool(m,'find')
        difftool(m,'zoom');time.sleep(.4);check('放大看改动，会话还在旁边',panel() and client(panel())[0]>width+80 and shown(d));grab(h,'06-full')
        difftool(panel(),'chat',True);time.sleep(.4);check('收起会话，改动占满',client(panel())[0]>width+400 and not shown(d));grab(h,'06-alone')
        difftool(panel(),'chat',True);time.sleep(.4);check('会话放回旁边',shown(d))
        difftool(panel(),'zoom',True);time.sleep(.4);check('还原成右侧栏',panel() and client(panel())[0]==width)
        # 拖左边的拖动条：变宽、长行跟着重排，双击恢复
        drag(m,(4,300),[(-i*10,0) for i in range(1,11)]);time.sleep(.3);check('拖宽改动栏',abs(client(m)[0]-width-100)<3);grab(h,'06-wide')
        u.SendMessageW(m,515,1,(300<<16)+4);time.sleep(.3);check('双击恢复宽度',client(m)[0]==width)
        difftool(m,'refresh')
        click(m,20,20);time.sleep(.3);check('改动栏折成细条',client(panel())[0]<100);grab(h,'07-fold')
        click(panel(),10,60);time.sleep(.3);check('细条展开',client(panel())[0]==width)
        click(m,60,42+26*2+13);time.sleep(.4)
        # 评论进草稿
        comment('SAVE-ONE',True);check('存下本条不动草稿',not text(d));grab(h,'09-saved')
        comment('CHAT-NOTE');check('评论进聊天草稿',text(d).startswith(opening));grab(h,'10-draft')
        check('评论后改动栏还在',panel())
        settext(d,'')
        # 底栏
        width,height=client(a)
        for x in (60,270,340):
            click(a,x,height-16);grab(h,'11-foot-'+str(x));dismiss(p,h);u.SendMessageW(a,0x100,27,0)
        # 正文和输入区的按钮
        click(a,width-113,height-177);grab(h,'12-mine');click(a,width-113,height-177)
        click(a,52,height-177);grab(h,'13-questions');click(a,52,height-177)
        click(a,width-54,height-56);time.sleep(.3)
        skills=child(p,h,'DecklineSkills');check('技能面板',skills);grab(h,'14-skills')
        if skills:u.SendMessageW(skills,0x100,27,0)
        # 侧边栏的进度和额度
        width,height=client(side())
        for x,name in ((119,'15-progress'),(191,'16-quota')):
            click(side(),x,height-32);time.sleep(.3);grab(h,name);click(side(),x,height-32)
        check('看完进度和额度还在原会话',shown(d))
        # 设置
        page=lambda:settings(p)
        click(side(),width-40,height-20);m=wait(page);time.sleep(.5);check('侧边栏齿轮打开设置',m)
        at='start'
        for name in TABS:at=settings_tab(m,at,name);grab(m,'18-settings-'+name)
        u.PostMessageW(m,0x100,27,1);time.sleep(.4);check('Esc 关掉设置',not page() and shown(d))
    elif case=='toursmall':
        frames=lambda:len([1 for hw,n in windows(p.pid) if n in ('DecklineWorkbench','DecklineSecond')])
        check('旧的双屏设置回到一个窗口',frames()==1 and panes()==1)
        def resize(width):
            u.SetWindowPos(h,0,0,0,width,790,0x16)
            time.sleep(.4)
        submit(d,'/new')
        # 会话按活动时间排，只记到秒。隔开一秒，列表顺序才固定。
        time.sleep(1.1)
        submit(d,'SECOND-CHAT')
        wait(lambda:calls().count('codex DONE')==2)
        time.sleep(.6)
        grab(h,'two-tabs')
        head('cli')
        wait(lambda:'CLI-READY' in calls(),10)
        time.sleep(.6)
        # CLI 开着，从侧边栏的会话列表换到另一条，再换回来。侧边栏的坐标从标题栏下面算起。
        bar=side()
        click(bar,189,243);time.sleep(.3);grab(h,'chats')
        # 没看过的排在前面，先各看一遍，顺序才不再变。
        for _ in range(2):click(bar,120,330);time.sleep(.35)
        seen=[]
        for y in (330,390,330,390):
            click(bar,120,y);time.sleep(.35);seen.append(shown(d));grab(h,'visit-'+str(len(seen)))
        print('侧边栏换会话后是否在聊天',seen)
        check('侧边栏能在 CLI 会话和聊天会话间换',len(set(seen[:2]))==2 and seen[:2]==seen[2:])
        if shown(d):
            click(bar,120,330 if seen[0]==False else 390);time.sleep(.3)
        check('从侧边栏回到 CLI 会话',not shown(d))
        for width in (1100,820,560):
            resize(width)
            grab(h,'cli-'+str(width))
            diff();time.sleep(.4)
            check('窄窗 %d 打开改动'%width,panel());grab(h,'diff-'+str(width))
            m=panel()
            difftool(m,'close');time.sleep(.4)
            check('窄窗 %d 关掉改动回到 CLI'%width,not panel() and not shown(d))
        # 刚从侧边栏跳过来，最左边多一个返回箭头，「聊天 | CLI」右移 24。
        click(a,109,54);check('已经在 CLI 时再点 CLI 不动',not shown(d))
        click(a,63,54);check('窄窗回到聊天',shown(d));grab(h,'chat-560')
        resize(1424)
        head('cli');check('放宽后还能进 CLI',not shown(d) and calls().count('CLI-READY')==1)
        # 关掉开着 CLI 的标签：CLI 一起收掉，落到另一条会话。
        x=client(a)[0]
        grab(h,'end')
    else:
        head('cli')
        wait(lambda:'CLI-READY' in calls(),10)
        time.sleep(.8)
        grab(h,'12-cli')
        check('CLI 里输入框藏起',not shown(d))
        check('CLI 里改动栏还在',panel())
        for ch in 'abc':u.SendMessageW(a,0x102,ord(ch),0)
        time.sleep(.3)
        check('CLI 收到键盘',typed().endswith('abc'))
        diff();check('CLI 里收起改动',not panel())
        diff();check('CLI 里打开改动',panel());time.sleep(1)
        click(panel(),60,42+26*2+13);time.sleep(.4)
        before=typed()
        comment('CLI-NOTE')
        time.sleep(.4)
        got=typed()[len(before):]
        print(repr(got))
        check('评论进 CLI 输入框','CLI-NOTE' in got and opening in got)
        check('评论没有替用户提交',got.startswith('\x1b[200~') and got.endswith('\x1b[201~'))
        check('仍停在 CLI',not shown(d));grab(h,'13-cli-note')
        head('chat');check('回到聊天',shown(d));check('聊天草稿没被改',not text(d))
        head('cli');check('再进 CLI 立刻显示',not shown(d));grab(h,'14-cli-again')
        # 全屏程序自己管滚动：滑块跟着滚轮走，滚到开头顶到最上面，滚回来停在最下面
        def wheel(ticks):
            for _ in range(abs(ticks)):
                pos=w.POINT(200,300);u.ClientToScreen(a,c.byref(pos))
                u.SendMessageW(a,0x20a,((120 if ticks>0 else -120)&65535)<<16,((pos.y&65535)<<16)|(pos.x&65535));time.sleep(.03)
            time.sleep(.4)
        def thumb(name):
            im=grab(a,name);x=client(a)[0]-16-6
            ys=[y for y in range(80,im.height-30) if im.getpixel((x,y))==(0x4d,0x48,0x41)]
            return (ys[0],ys[-1]) if ys else None
        def rolled():return int([s for s in calls().splitlines() if 'CLI-FULL' in s][-1].split()[-1])
        for ch in 'FULL':u.SendMessageW(a,0x102,ord(ch),0)
        wait(lambda:'CLI-FULL' in calls(),6);time.sleep(.4)
        low=thumb('14-full-end');wheel(8);some=rolled();mid=thumb('14-full-some')
        for _ in range(12):wheel(8)
        top=thumb('14-full-top');most=rolled()
        for _ in range(12):wheel(-9)
        back=thumb('14-full-back');print('滑块',low,mid,top,back,'程序滚到',some,most,rolled())
        check('全屏程序里滑块先停在最下面',low and low[1]>client(a)[1]-60)
        check('往上滚，滑块跟着上去',some>0 and mid and mid[0]<low[0]-10)
        check('滚到开头，滑块顶到最上面',top and most>some and top[0]<mid[0] and top[0]<125)
        check('滚回来，滑块回到最下面',rolled()==0 and back and abs(back[1]-low[1])<4)
        u.SendMessageW(a,0x102,ord('q'),0);time.sleep(.4)
        head('search');check('CLI 里点查找仍停在 CLI',not shown(d));grab(h,'15-find')
        click(a,client(a)[0]-68-29,54);time.sleep(.3)
        head('more');check('CLI 里点更多仍停在 CLI',not shown(d));grab(h,'15-more')
        head('more')
        # 底栏和聊天是同一条：点型号弹出面板，Esc 收起，CLI 不受影响
        before=typed()
        click(a,60,client(a)[1]-16);time.sleep(.3);check('CLI 里打开型号面板',not shown(d));grab(h,'15-model')
        u.SendMessageW(a,0x100,27,0);time.sleep(.2)
        check('Esc 只收面板，没打进 CLI',typed()==before)
        # 布局来回换，CLI 一直开着
        check('更多收起后还在 CLI',not shown(d))
        layout(1,'16-two');check('两栏并排',panes()==2)
        frames=lambda:len([1 for hw,n in windows(p.pid) if n in ('DecklineWorkbench','DecklineSecond')])
        layout(2,'17-overview');check('项目放到第二块屏幕',frames()==2 and not shown(d))
        layout(3,'17-split');check('会话分到两个窗口',frames()==2 and not shown(d))
        layout(0,'17-one');check('回到一栏',panes()==1 and frames()==1)
        check('改动栏跟着展开',panel() and client(panel())[0]>300)
        # 新标签和回到 CLI 标签
        click(a,178,18);time.sleep(.3);grab(h,'20-add')
        dismiss(p,h)
        check('CLI 没被重开',calls().count('CLI-READY')==1)
        head('chat');check('最后回到聊天',shown(d))
        head('cli');check('最后再进 CLI',not shown(d))
    stop(p,h)
    print(kept())
    assert bg.poll() is None and not wrong,wrong
def other():
    global ui
    bg=livehost()
    p,h,d=start()
    if case=='rapid':
        for i in range(10):
            if i%2:
                (root/'claude').unlink(missing_ok=True)
                submit(d,'busy '+str(i))
                wait(lambda:calls().count('claude WORK')==i//2+1)
            t=time.monotonic()
            close(h)
            old=p
            p,h,d=start()
            print(i,round(1000*(time.monotonic()-t)),flush=True)
            assert old.wait(3)==0 and bg.poll()==None
            if i%2:
                touch('claude')
                wait(lambda:calls().count('claude DONE')==i//2+1)
                time.sleep(.55)
                assert not text(d)
        stop(p,h)
        assert calls().count('claude WORK')==5 and not rows()[0][0]['subscription']
        return
    else:
        initial_config()
        submit(d,'test-local')
        wait(lambda:'turn/start' in calls())
        if case!='delay':wait(lambda:'RUNNING' in calls())
        if case=='stress':wait(lambda:'increment 500' in calls())
        settext(d,'fresh draft')
        stop(p,h)
        if case=='swap':
            ui=root/ui.name
            shutil.copy(release/ui.name,ui)
            assert not (root/host.name).exists()
        p,h,d=start()
        assert text(d)=='fresh draft' and bg.poll()==None
        touch('running')
    if case=='stress':
        starttime=time.monotonic()
        latencies=[]
        while time.monotonic()-starttime<17:
            now=time.monotonic()
            assert text(d)=='fresh draft'
            latencies.append(time.monotonic()-now)
            time.sleep(.05)
        assert 'PATCH' in calls()
        print('samples',len(latencies),'peak ms',max(latencies)*1000)
        assert len(latencies)>200
        grab(u.GetParent(d),'patch')
    touch('codex')
    wait(lambda:'codex DONE' in calls())
    time.sleep(.75)
    if case=='stress':grab(u.GetParent(d),'finished')
    stop(p,h)
    assert calls().count('turn/start')==1
    row=rows()[0][0]
    assert not row['subscription'] and not row['unsent'] and not row['spare'] and row['outcome']==0
    assert row['draft']['text']=='fresh draft'
    assert bg.poll()==None
    if case=='stress':
        for proc in [q for q in procs if q!=bg]:
            entries=[list(map(int,line.split())) for line in (root/f'seq-{proc.pid}.log').read_text().splitlines()]
            seq=[n for _,_,n,_ in entries if n]
            assert seq and seq==list(range(1,len(seq)+1)),seq[:100]
            count=sum(b for _,_,_,b in entries)
            print('seq',proc.pid,len(seq),'bytes',count)
        assert count==6000*1810,count
try:
    if case in ('editor','versions'):extras()
    elif case.startswith('terminal') or case in ('wrong','quit','crash','layout','image','queue','ask','native','providers'):extras()
    elif case in ('late','lateagy','restart','restarthalf','restartagy','quota'):late_host()
    elif adjusting:adjust()
    elif case=='reboot':reboot()
    elif case=='taskbar':taskbar()
    elif case=='scroll':scroll()
    elif case=='split':split()
    elif case=='skills':skills()
    elif case=='welcome':welcome()
    elif case in ('teamchain','teampair'):teamwork()
    elif case=='teamtalk':talk()
    elif case=='teamcli':reallead() if real else leadcli()
    elif case=='teammates':mates()
    elif case=='finder':finder()
    elif case=='projects':projects()
    elif case.startswith('tour'):tour()
    elif agents:relay()
    else:other()
    print('PASS',case,flush=True)
except:
    # 留一张失败时的画面。
    for win,name in windows(procs[-1].pid) if procs else []:
        if name in ('DecklineWorkbench','DecklineSecond','DecklineSkillCenter'):grab(win,'failed'+name[8:])
    print(calls()[-1600:])
    print([(f.name,f.stat().st_size) for f in sorted(wb.iterdir()) if f.is_file()])
    if desk.exists():print(str(rows())[:1300])
    for f in root.glob('err*'):
        if f.stat().st_size:print(f.read_text(encoding='utf8')[-500:])
    raise
finally:
    touch('exit')
    for p in reversed(procs):
        if p.poll() is None:
            for h,n in windows(p.pid):
                if n=='DecklineWorkbench':u.PostMessageW(h,0x8000+165,0,0)
            try:p.wait(.45)
            except subprocess.TimeoutExpired:
                p.terminate()
                p.wait(2)
