//! 编辑区的 `/` 菜单。工作台动作在本机执行，客户端自带的指令原样交给客户端，只有终端里才有的切到 CLI 执行。
use super::*;
mod files;
pub(super) mod native;
use crate::language::tr;
pub(super) use files::READY;

/// 选中后做什么。
#[derive(Clone,Debug,PartialEq)]
pub(super) enum Run {
    /// 工作台自己的动作。
    Local,
    /// 客户端自带，直接发出去。
    Send,
    /// 客户端自带，先填进输入框补参数。
    Fill,
    /// 只能在终端里用，切到 CLI 执行。
    Cli,
    /// 在技能面板里查找这个名字。
    Skills,
    /// 把项目文件加为附件。
    File(PathBuf),
    /// 提示文字，选中不做事。
    Note,
}

#[derive(Clone,Debug,PartialEq)]
pub(super) struct Entry { pub(super) name:String,pub(super) note:String,pub(super) run:Run }

fn hint(text:&str)->Entry { Entry { name:String::new(),note:text.into(),run:Run::Note } }

fn locals()->Vec<Entry> {
    [
    ("clear",tr("清空上下文，原会话留在历史里","Clear context, keep history")),
    ("new",tr("新建同类会话","New chat")),
    ("resume",tr("会话和历史记录","Chats and history")),
    ("model",tr("模型和推理强度","Model and reasoning")),
    ("usage",tr("用量、额度和上下文","Usage, limits and context")),
    ("cli",tr("切到 CLI 接着用这条会话","Continue this chat in the CLI")),
    ("team",tr("单人和团队模式","Solo and team modes")),
    ("skills",tr("查找技能，添加到当前草稿","Find skills for this draft")),
    ("permissions",tr("查看或切换会话权限","Session permissions")),
    ("diff",tr("工作区改动与评论","Changes and comments")),
    ("search",tr("查找对话内容","Find in chat")),
    ("queue",tr("切换为排队发送","Queue while working")),
    ("steer",tr("切换为立即调整","Steer while working")),
    ("attach",tr("添加文件或图片","Attach file or image")),
    ("relay",tr("手动协作…","Manual collaboration…")),
    ("stop",tr("停止当前任务","Stop current task")),
    ("layout",tr("窗口布局与双屏","Window and display layout")),
    ("join",tr("合并左右窗口","Join panes")),
    ("preview",tr("本地试发与记录回放","Preview and replay")),
    ("help",tr("显示全部指令","All commands")),
    ].into_iter().map(|(name,note)|Entry { name:name.into(),note:note.into(),run:Run::Local }).collect()
}

/// 常用的别名和手误。
fn alias(name:&str)->&str {
    match name { "docotr"=>"doctor","cost"|"quota"=>"usage","models"|"effort"=>"model","history"=>"resume","skill"=>"skills","solo"=>"team",_=>name }
}

/// 按输入筛选。同名优先，其次开头相同、名字里包含，最后才看说明，`/cl` 不会被说明里的 Claude 抢走。
fn matching(all:Vec<Entry>,q:&str)->Vec<Entry> {
    let q=q.to_lowercase();
    let q=alias(&q);
    let rank=|e:&Entry|{
        let name=e.name.to_lowercase();
        if name==q { Some(0) } else if name.starts_with(q) { Some(1) } else if name.contains(q) { Some(2) } else if e.note.to_lowercase().contains(q) { Some(3) } else { None }
    };
    let mut rows=all.into_iter().filter_map(|e|rank(&e).map(|r|(r,e))).collect::<Vec<_>>();
    if !q.is_empty() { rows.sort_by_key(|r|r.0); }
    rows.into_iter().map(|r|r.1).collect()
}

#[derive(Default)]
pub(super) struct Menu {
    key:u64,
    token:String,
    pub open:bool,
    entries:Vec<Entry>,
    first:usize,
    selected:usize,
    wheel:ListWheel,
    pub(super) hover:Option<usize>,
    pub(super) more:bool,
    /// 这些行上方画分组细线。
    breaks:Vec<usize>,
    /// 选中后保留草稿，不把它当作刚输入的指令删掉。
    preserve:bool,
    scan:Option<files::Scan>,
    /// 打开技能面板时先填好的名字。
    pub(super) filter:String,
}

impl Menu {
    fn pick(key:u64,names:&[&str])->Self {
        let mut all=locals();
        all.push(Entry { name:"draft".into(),note:tr("复制到草稿（不发送）","Copy to other draft without sending").into(),run:Run::Local });
        let entries=names.iter().filter_map(|n|all.iter().find(|e|e.name==*n).cloned()).collect();
        Self { key,open:true,preserve:true,entries,..Default::default() }
    }
    /// 右上角「更多」。
    pub(super) fn more(key:u64,redirect:bool)->Self {
        Self { more:true,breaks:vec![2,4],..Self::pick(key,&["resume","preview","relay","draft",if redirect { "queue" } else { "steer" }]) }
    }
    /// 窄窗口的「＋」。
    pub(super) fn extras(key:u64,token:String)->Self { Self { token,..Self::pick(key,&["attach","skills"]) } }

    fn first_row(&self,rows:usize)->usize { self.first.min(self.entries.len().saturating_sub(rows)) }

    fn size(&self,w:f32,left:f32,bottom:f32,header:f32)->(f32,f32,f32,usize) {
        let x=if self.more { (w-418.).max(8.) } else { (left+20.).min((w-348.).max(8.)) };
        let width=(w-x-14.).min(if self.more || self.preserve { 404. } else { 560. });
        let room=bottom-header;
        let rows=(((room-19.)/34.) as usize).clamp(1,if self.more { 9 } else { 10 }).min(self.entries.len());
        let y=if self.more { header+2. } else { bottom-rows as f32*34.-15. };
        (x,y,width,rows)
    }
}

impl App {
    /// 收起右上角的「更多」菜单，正在输入的 `/` 指令不动。
    pub(super) fn close_more(&mut self) {
        if self.commands.more && std::mem::take(&mut self.commands.open) { unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); } }
    }

    /// 直接输入完整的工作台指令并回车时，不等菜单刷新也按指令执行，不当成对话发出去。
    pub(super) fn local_query(&mut self)->bool {
        if self.chat.menu || self.chat.compose.btw || self.chat.tasks.answering()
            || !(2..=32).contains(&unsafe { GetWindowTextLengthW(self.draft.hwnd) }) { return false }
        let text=self.draft.text().trim().to_lowercase();
        let Some(name)=text.strip_prefix('/').map(alias) else { return false };
        if !locals().iter().any(|e|e.name==name) { return false }
        self.draft.replace("");
        self.sync_draft_badge();
        self.commands.open=false;
        self.run_local(name);
        true
    }

    pub(super) fn command_changed(&mut self) -> bool {
        let was=self.commands.open;
        self.commands.scan=None;
        self.commands.open=false;
        // 顺便问草稿只发往 BTW：不匹配本机指令，`/stop` 等按普通提问文字处理，不触碰主任务。
        if self.chat.menu || self.chat.tasks.answering() || self.chat.compose.btw { return was }
        let len=unsafe { GetWindowTextLengthW(self.draft.hwnd) };
        if !(1..=8192).contains(&len) { return was }
        let text=self.draft.text();
        let token=text.rsplit(char::is_whitespace).next().unwrap_or("");
        if token.len()>96 || !(token.starts_with(['$','@']) || token==text && token.starts_with('/')) { return was }
        let mut scan=None;
        let mut breaks=vec![];
        let find=|name:&str|Entry { name:name.into(),note:format!("{} {name}",tr("在技能中查找","Find skill")),run:Run::Skills };
        let entries=if let Some(q)=token.strip_prefix('/') {
            let (native,loading)=native::list(self.hwnd,self.chat.agent(),&self.directory,self.chat.profile().hide);
            let mut all=locals();
            all.retain(|e|(e.name!="cli" && e.name!="team") || !self.chat.temporary);
            // 最常用的几条在前，接着是客户端自带的，其余工作台动作放最后。
            let rest=all.split_off(all.iter().position(|e|e.name=="skills").unwrap_or(all.len()));
            if q.is_empty() { breaks=vec![all.len(),all.len()+native.len()]; }
            all.extend(native);
            all.extend(rest);
            let mut rows=matching(all,q);
            if rows.is_empty() && !loading && !q.contains(['/','\\',':']) { rows.push(find(q)); }
            if loading { rows.push(hint(tr("正在读取客户端自带的指令…","Loading built-in commands…"))); }
            rows
        } else if let Some(name)=token.strip_prefix('$') { vec![find(name)] }
        else {
            if token.len()>1 { scan=Some(files::Scan::start(self.hwnd,self.directory.clone(),token)); }
            if scan.is_some() { vec![hint(tr("正在查找项目文件…","Finding project files…"))] } else { Menu::pick(0,&["attach"]).entries }
        };
        self.commands=Menu { key:self.chat.key,open:!entries.is_empty(),entries,breaks,scan,token:text,..Default::default() };
        was || self.commands.open
    }

    /// 客户端的指令表读回来了，菜单还开着就补上，并保持已选中的那一条。
    pub(super) fn natives_ready(&mut self) {
        if !self.commands_visible() || self.commands.preserve || !self.commands.token.starts_with('/') { return }
        let (first,selected)=(self.commands.first,self.commands.selected);
        let picked=self.commands.entries.get(selected).cloned();
        self.command_changed();
        if selected>0 && let Some(i)=self.commands.entries.iter().position(|e|Some(e)==picked.as_ref()) { self.commands.selected=i; self.commands.first=(first+i).saturating_sub(selected); }
    }

    pub(super) fn commands_visible(&self)->bool {
        self.commands.open && self.commands.key==self.chat.key && !self.chat.menu && !self.chat.tasks.answering()
            && (self.commands.more || !self.chat.compose.btw && self.draft.text()==self.commands.token)
    }

    pub(super) fn input_left(&self,w:f32)->f32 {
        let left=self.reader.nav_width(w);
        if w-left<500. { 0. } else { left }
    }

    fn command_area(&self,w:f32,h:f32)->(f32,f32,f32,usize) {
        self.commands.size(w,self.input_left(w),h-FOOT-self.composer(h)-self.file_bar()-self.task_bar(),self.header_height())
    }

    pub(super) fn draw_commands(&self,p:&Paint,w:f32,h:f32) {
        if !self.commands_visible() { return }
        let menu=&self.commands;
        let (x,y,width,rows)=self.command_area(w,h);
        let height=rows as f32*34.+12.;
        p.bubble(x,y,width,height,8.);
        let first=menu.first_row(rows);
        let shown=menu.entries.iter().skip(first).take(rows);
        // 说明对齐在这一屏最长的名字后面，长技能名不会压住说明。
        let longest=shown.clone().filter(|e|!matches!(e.run,Run::File(_)|Run::Note|Run::Skills)).map(|e|e.name.len()).max().unwrap_or(0) as f32;
        let column=if menu.more || longest==0. { 17. } else { (34.+longest*8.2).clamp(112.,width*0.56) };
        for (i,e) in shown.enumerate() {
            let top=y+6.+34.*i as f32;
            let active=i+first==menu.selected;
            let hot=menu.hover==Some(first+i);
            if (active || hot) && e.run!=Run::Note { p.round(x+6.,top,width-12.,32.,5.,self.motion.menu_color(active,hot)); }
            if i>0 && menu.breaks.contains(&(first+i)) { p.fill(x+14.,top-1.,width-28.,1.,PAL.line); }
            let tag=if menu.more { "" } else { match e.run { Run::Cli=>"CLI",Run::Send|Run::Fill=>self.chat.agent(),_=>"" } };
            let end=if tag.is_empty() { 36. } else { 74. };
            let tone=if active || hot { PAL.text } else { PAL.muted };
            let named=!menu.more && !matches!(e.run,Run::File(_)|Run::Note|Run::Skills);
            if named { p.line(x+17.,top+4.,column-26.,&format!("/{}",e.name),&p.fonts.single_bold,if active || hot { PAL.text } else { PAL.link }); }
            let left=if named { column } else { 17. };
            p.line(x+left,top+4.,width-left-end,&e.note,&p.fonts.single,tone);
            if !tag.is_empty() { p.line(x+width-68.,top+4.,54.,tag,&p.fonts.caption,if e.run==Run::Cli { PAL.gold } else { PAL.muted }); }
            else if hot || active && menu.hover.is_none() && e.run!=Run::Note { p.line(x+width-34.,top+4.,24.,"›",&p.fonts.single_bold,PAL.text); }
        }
        if rows<menu.entries.len() {
            let unit=(height-12.)/menu.entries.len() as f32;
            p.fill(x+width-5.,y+6.+first as f32*unit,3.,(rows as f32*unit).max(12.),PAL.track);
        }
    }

    pub(super) fn command_wheel(&mut self,w:f32,h:f32,x:f32,y:f32,delta:i16)->bool {
        if !self.commands_visible() { return false }
        let (l,t,width,rows)=self.command_area(w,h);
        if !(l..l+width).contains(&x) || !(t..t+12.+rows as f32*34.).contains(&y) { return false }
        let menu=&mut self.commands;
        menu.first=menu.wheel.scroll(delta,menu.first_row(rows),menu.entries.len(),rows);
        menu.hover=None;
        true
    }

    pub(super) fn command_mouse(&mut self,w:f32,h:f32,x:f32,y:f32,click:bool)->bool {
        if !self.commands_visible() { return false }
        let input=h-FOOT-self.composer(h);
        if click && !self.commands.more && matches!(self.input_layout(w,input).hit(x,y),Some((composer::Input::Main,_))) {
            if self.painted==Some(self.controls_state(input)) { self.command_key(13); }
            return true
        }
        let (l,t,width,rows)=self.command_area(w,h);
        self.commands.hover=None;
        if !(l..l+width).contains(&x) || !(t..t+12.+rows as f32*34.).contains(&y) {
            if click { self.commands.open=false; }
            return click
        }
        if y<t+6. { return true }
        let i=((y-t-6.)/34.) as usize;
        self.commands.first=self.commands.first_row(rows);
        if i<rows && self.commands.first+i<self.commands.entries.len() {
            self.commands.hover=Some(self.commands.first+i);
            if click { self.commands.selected=self.commands.first+i; self.command_key(13); }
            else { self.motion.hover(self.hwnd,Some([l+6.,t+6.+34.*i as f32,width-12.,32.])); }
        }
        true
    }

    pub(super) fn command_key(&mut self,vk:usize) {
        let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let (_,_,_,rows)=self.command_area(w,h);
        let menu=&mut self.commands;
        if vk==27 { menu.open=false; return }
        menu.hover=None;
        menu.first=menu.first_row(rows);
        if !(menu.first..menu.first+rows).contains(&menu.selected) {
            menu.selected=if vk==38 { menu.first+rows-1 } else { menu.first };
            return
        }
        if matches!(vk,38|40) {
            menu.selected=menu.selected.saturating_add_signed(if vk==38 { -1 } else { 1 }).min(menu.entries.len()-1);
            menu.first=menu.first.min(menu.selected).max((menu.selected+1).saturating_sub(rows));
            return
        }
        let Some(entry)=menu.entries.get(menu.selected).cloned() else { menu.open=false; return };
        // 兜底：输入框内的指令菜单在顺便问模式下一律不执行，只有右上角「更多」菜单不受发送方式影响。
        if !menu.more && self.chat.compose.btw { menu.open=false; return }
        let hwnd=self.hwnd;
        let submit=||unsafe { let _=PostMessageW(Some(hwnd),SUBMIT,WPARAM(0),LPARAM(0)); };
        match entry.run {
            // 文件还在找时不动；指令表还没读回来就照输入的内容发出。
            Run::Note=>{ if menu.scan.is_none() { menu.open=false; submit(); } return }
            Run::Send|Run::Fill=>{
                let now=vk==13 && entry.run==Run::Send;
                self.draft.replace(&if now { format!("/{}",entry.name) } else { format!("/{} ",entry.name) });
                self.commands.open=false;
                if now { submit(); } else { self.draft.select(0x7fff_ffff,0x7fff_ffff); self.draft.focus(false); }
                return
            }
            _=>{}
        }
        let (more,preserve)=(menu.more,menu.preserve);
        menu.open=false;
        if !preserve && entry.run!=Run::Skills {
            let prefix=menu.token.rsplit_once(char::is_whitespace).map_or(0,|(_,b)|menu.token[..menu.token.len()-b.len()].encode_utf16().count());
            self.draft.select(prefix as u32,u32::MAX);
            self.draft.insert("");
            self.sync_draft_badge();
        }
        match entry.run {
            Run::File(path)=>if let Err(e)=self.attach(hwnd,vec![self.directory.join(path)]) { self.info=e; },
            Run::Cli=>self.open_cli(Some(format!("/{}",entry.name))),
            Run::Skills=>unsafe { self.commands.filter=entry.name; let _=PostMessageW(Some(hwnd),SKILLS,WPARAM(1),LPARAM(self.chat.key as isize)); },
            _=>self.run_local(&entry.name),
        }
        if more { self.show_header_info(); }
    }

    fn run_local(&mut self,name:&str) {
        self.info.clear();
        let hwnd=self.hwnd;
        let post=|msg,wp|unsafe { let _=PostMessageW(Some(hwnd),msg,WPARAM(wp),LPARAM(self.chat.key as isize)); };
        match name {
            "model"=>self.open_meter(hwnd,meter::Tab::Models,false),
            "usage"=>self.open_meter(hwnd,meter::Tab::Usage,true),
            "permissions"=>post(PERMISSIONS,0),
            "team"=>post(TEAM,0),
            "cli"=>self.open_cli(None),
            "skills"=>post(SKILLS,1),
            "diff"=>post(CHANGES,0),
            "attach"=>post(ADD,0),
            "search"=>self.show_search(),
            "clear"|"new"=>{
                let agent=self.chat.agent();
                let flow=self.chat.flow;
                self.reset_saved();
                if name=="clear" { self.use_current_mode(); }
                self.add_agent(agent,self.sessions.mode);
                self.chat.flow=flow;
            }
            "resume"=>self.browse(hwnd,None),
            "queue"|"steer"=>self.set_send_mode(name=="steer"),
            "relay"|"draft"=>{
                let (msg,arg)=if name=="relay" { (RELAY_MENU,0) } else { (COPY_DRAFT,self.chat.turn) };
                if unsafe { PostMessageW(Some(hwnd),msg,WPARAM(self.chat.key as usize),LPARAM(arg as isize)) }.is_err() {
                    self.info=tr("操作未完成，请重试","Action failed. Try again.").into();
                }
            }
            "stop" if self.chat.busy || self.replay.is_some()=>self.submit(hwnd),
            "stop"=>self.info=tr("当前没有运行中的任务","No running task").into(),
            "preview"=>self.switch(!self.chat.active),
            "join"=>workspace::join(hwnd),
            "layout"=>workspace::pick_layout(hwnd),
            _=>{
                self.draft.replace("/");
                self.command_changed();
                self.draft.select(1,1);
                self.draft.focus(false);
            }
        }
    }

    pub(super) fn set_send_mode(&mut self,now:bool) {
        self.set_mode(if now { super::steer::Mode::Steer } else { super::steer::Mode::Later });
    }
}

// 组字开始到首个拼音、候选词提交到结束消息之间，IMM 的字符串都可能暂时为空。
thread_local! { static COMPOSITION:std::cell::Cell<HWND>=std::cell::Cell::new(HWND::default()); }

pub(super) fn ime_event(hwnd:HWND,msg:u32) {
    match msg {
        WM_IME_STARTCOMPOSITION=>COMPOSITION.set(hwnd),
        WM_IME_ENDCOMPOSITION|WM_KILLFOCUS|WM_NCDESTROY if COMPOSITION.get()==hwnd=>COMPOSITION.set(HWND::default()),
        _=>{}
    }
}

pub(super) fn composing(hwnd:HWND)->bool {
    if hwnd.is_invalid() { return false }
    if COMPOSITION.get()==hwnd { return true }
    use windows::Win32::UI::Input::Ime::*;
    unsafe {
        let ctx=ImmGetContext(hwnd);
        if ctx.is_invalid() { return false }
        let len=ImmGetCompositionStringW(ctx,GCS_COMPSTR,None,0);
        let _=ImmReleaseContext(hwnd,ctx);
        len>0
    }
}

#[test]
fn wheel_moves_the_page_without_changing_or_invoking_the_command() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.draft.replace("/");
    app.command_changed();
    app.draw(hwnd).unwrap();
    let (w,h)=(app.size.0 as f32/app.scale,app.size.1 as f32/app.scale);
    let (x,y,_,rows)=app.command_area(w,h);
    assert!(!app.command_wheel(w,h,0.,0.,-120));
    for _ in 0..4 { assert!(app.command_wheel(w,h,x+25.,y+17.,-30)); }
    assert_eq!((app.commands.first_row(rows),app.commands.selected),(3,0));
    app.draw(hwnd).unwrap();
    app.command_key(13);
    assert_eq!(app.commands.selected,3);
    assert!(app.commands_visible() && !app.chat.busy && !app.chat.meter.open());
    app.command_key(40);
    assert_eq!(app.commands.selected,4);
    app.command_wheel(w,h,x+25.,y+17.,120);
    assert_eq!((app.commands.first_row(rows),app.commands.selected),(0,4));
    assert_eq!(app.draft.text(),"/");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
