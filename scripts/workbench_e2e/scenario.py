"""在私有桌面驱动实际的 v9 发布版。只向本次创建的窗口投递消息。

使用 run.py 准备模拟 CLI 和不同协议的 Host。界面坐标以双屏、100% 缩放、
主窗口客户区 1918 × 1031 为基准，其他显示配置需要重新量取按钮位置。
"""
import ctypes as c
from ctypes import wintypes as w
import json, os, pathlib, shutil, struct, subprocess, sys, time, uuid
from PIL import Image, ImageChops

here=pathlib.Path(__file__).resolve().parent
lab=here.parents[1]/'target'/'v9-lab'
if len(sys.argv)!=2 or not sys.argv[1].isalpha() or not __debug__:
    raise SystemExit('请使用 run.py 运行场景，保留断言')
root=lab/(sys.argv[1]+str(os.getpid())+'-'+str(time.time_ns()))
root.mkdir()
case=sys.argv[1]
print(root,flush=True)
theme=os.environ.get('LAB_THEME','warm')
os.environ['DECKLINE_TEST_SEQ']='1'
release=lab.parent/'polish-verify-v9/release'
ui=release/'deckline-workbench.exe'
host=release/'deckline-host.exe'
os.environ['LAB_HOST']=str(host)
agents=case not in ('delay','rapid','image','stress','ask','queue','swap','layout','quit','wrong','crash')
if agents or case=='rapid':
    for n in ('claude','agy'):shutil.copy(lab/'shim.exe',root/(n+'.exe'))
os.environ.update(LAB_PY=sys.executable,LAB_AGENT=str(here/'mock.py'),LAB_CASE=case,PYTHONUTF8='1')
for key in ['DECKLINE_REAL_GIT','DECKLINE_REAL_GLAB','DECKLINE_REAL_GH','CODEX_THREAD_ID','DECKLINE_GIT_AGENT']:os.environ.pop(key,None)
(root/'codex-zh.cmd').write_text('@echo off\n"'+sys.executable+'" -u "'+str(here/'mock.py')+'" codex\n')
os.environ.update(DECKLINE_DATA_DIR=str(root),DECKLINE_HOST_PIPE=root.name,DECKLINE_HOST_IDLE_MS='3500',LOCALAPPDATA=str(root),APPDATA=str(root),USERPROFILE=str(root),HOME=str(root),CODEX_HOME=str(root/'codex'),PATH=str(root)+r';C:\Windows\System32;C:\Windows')
u=c.windll.user32
u.CreateDesktopW.restype=c.c_void_p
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
    return sorted(edits)[side][1] if edits else None
procs=[]
class Process:
    def __init__(self,exe=None):
        exe=str(exe or ui)
        k=c.windll.kernel32
        si=c.create_string_buffer(104)
        name=c.create_unicode_buffer(root.name)
        struct.pack_into('I',si,0,104)
        struct.pack_into('Q',si,16,c.addressof(name))
        pi=c.create_string_buffer(24)
        assert k.CreateProcessW(exe,None,None,None,False,0,None,None,si,pi),k.GetLastError()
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
def start(exe=None):
    p=Process(exe)
    procs.append(p)
    def find():
        assert p.poll() is None, ('unexpected exit',p.returncode)
        return next((h for h,n in windows(p.pid) if n=='DecklineWorkbench'),None)
    frame=wait(find)
    draft=wait(lambda:edit(p,frame))
    time.sleep(.38)
    return p,frame,draft
def close(h):assert u.PostMessageW(h,16,0,0)
class Blob(c.Structure):_fields_=[("n",w.DWORD),("p",c.c_void_p)]
def decode(b):
    dst=Blob()
    buf=c.create_string_buffer(b)
    assert c.windll.crypt32.CryptUnprotectData(c.byref(Blob(len(b),c.addressof(buf))),None,None,None,None,1,c.byref(dst))
    s=c.string_at(dst.p,dst.n).decode()
    c.windll.kernel32.LocalFree(c.c_void_p(dst.p))
    return s

wb=root/'Deckline/Workbench'
desk=wb/'desk.bin'
def snapshot():
    b=desk.read_bytes()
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
def submit(d,s):
    settext(d,s)
    u.SendMessageW(u.GetParent(d),0x8004,0,0)
    assert not text(d),text(d)
def stop(p,h,quick=True):
    u.SendMessageW(h,16,int(quick),0)
    assert p.wait(5)==0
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
def grab(h,name):
    g=c.windll.gdi32
    width,height=client(h)
    dc=u.GetDC(h)
    mem=g.CreateCompatibleDC(dc)
    bmp=g.CreateCompatibleBitmap(dc,width,height)
    old=g.SelectObject(mem,bmp)
    assert u.PrintWindow(h,mem,3)
    raw=c.create_string_buffer(width*height*4)
    info=struct.pack('IiiHHIIiiII',40,width,-height,1,32,0,0,0,0,0,0)
    assert g.GetDIBits(mem,bmp,0,height,raw,info,0)
    im=Image.frombytes('RGB',(width,height),raw.raw,'raw','BGRX')
    g.SelectObject(mem,old)
    g.DeleteObject(bmp)
    g.DeleteDC(mem)
    u.ReleaseDC(h,dc)
    im.save(lab/(case+'-'+theme+'-'+os.environ.get('LAB_LANGUAGE','zh')+'-'+name+'.png'))
    print(name,h,width,height,flush=True)
    return im
def click(h,x,y):
    xy=(int(y)<<16)+int(x)
    for m,b in [(512,0),(513,1),(514,0)]:u.SendMessageW(h,m,b,xy)
    time.sleep(.28)
def drop(h):
    k=c.windll.kernel32
    k.GlobalAlloc.restype=k.GlobalLock.restype=c.c_void_p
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
    wb.mkdir(parents=True,exist_ok=True)
    (wb/'projects.txt').write_text('theme|'+theme+'\nlanguage|'+os.environ.get('LAB_LANGUAGE','zh')+'\n',encoding='utf8')
    if case=='wrong':host=lab/'mismatch-build/release/deckline-host.exe'
    bg=livehost()
    p,h,d=start()
    a=u.GetParent(d)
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
            x=width//2
            u.SendMessageW(a,512,0,((height-13)<<16)+x)
            for trial in range(20):
                for z in range(100):
                    u.PostMessageW(a,512,0,((height-13)<<16)+x)
                    u.PostMessageW(a,15,0,0)
                time.sleep(.035)
                im2=grab(a,str(w0)+'-hover')
                card=ImageChops.difference(im,im2).crop((10,470,width-10,595)).getbbox()
                if card and card[0]==2 and card[2]==width-22 and card[3]==120 and card[1]<=56 and im.crop((0,0,width,470)).tobytes()==im2.crop((0,0,width,470)).tobytes():break
                time.sleep(.3)
            time.sleep(.7)
            r=w.RECT()
            u.GetWindowRect(d,c.byref(r))
            pt=w.POINT(r.left,r.top)
            u.ScreenToClient(a,c.byref(pt))
            rect=ImageChops.difference(im,im2).crop((10,470,width-10,595)).getbbox()
            print('edit top',pt.y,'card',rect)
            assert rect and rect[0]==2 and rect[2]==width-22 and rect[3]==120 and rect[3]+470<=pt.y-4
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
            click(a,90,666)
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
        click(a,890,861)
        submit(d,'steer-one')
        wait(lambda:'STEER' in calls())
        time.sleep(.4)
        click(a,890,861)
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
    right=edit(p,h,-1)
    assert d!=right
    submit(right,'请让另外两位协作处理 LAB-ORDER')
    first='codex' if case=='coldcodex' else 'agy' if case=='coldgemini' else 'claude'
    wait(lambda:first+' WORK' in calls())
    if case in ('parallel','partial'):wait(lambda:'codex WORK' in calls())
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
        assert orders()[0]['paused'] and orders()[0]['git'] and 'codex WORK' not in calls()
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
        submit(d,'test-v9')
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
    if case in ('wrong','quit','crash','layout','image','queue','ask'):extras()
    elif agents:relay()
    else:other()
    print('PASS',case,flush=True)
except:
    print(calls()[-1600:])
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
            except subprocess.TimeoutExpired:p.terminate()
