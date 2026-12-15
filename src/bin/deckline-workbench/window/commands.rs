//! 编辑区的命令在本机解析。选择条目后只执行对应的工作台动作，未知指令保留给用户。
use super::*;

fn commands()->[(&'static str,&'static str);19] { [
    ("skills",crate::language::tr("查找技能，添加到当前草稿","Find skills for this draft")),
    ("model",crate::language::tr("模型和推理强度","Model and reasoning")),
    ("usage",crate::language::tr("用量与上下文","Usage and context")),
    ("diff",crate::language::tr("工作区改动与评论","Changes and comments")),
    ("clear",crate::language::tr("清空上下文，保留原会话和历史","Clear context, keep history")),
    ("resume",crate::language::tr("会话和历史记录","Chats and history")),
    ("search",crate::language::tr("查找对话内容","Find in chat")),
    ("queue",crate::language::tr("切换为排队发送","Queue while working")),
    ("steer",crate::language::tr("切换为立即调整","Steer while working")),
    ("attach",crate::language::tr("添加文件或图片","Attach file or image")),
    ("relay",crate::language::tr("手动协作…","Manual collaboration…")),
    ("review",crate::language::tr("填入检查改动的提示词","Draft a review request")),
    ("plan",crate::language::tr("填入制定计划的提示词","Draft a planning request")),
    ("stop",crate::language::tr("停止当前任务","Stop current task")),
    ("preview",crate::language::tr("本地试发与记录回放","Preview and replay")),
    ("join",crate::language::tr("合并左右窗口","Join panes")),
    ("help",crate::language::tr("显示全部指令","All commands")),
    ("new",crate::language::tr("新建同类会话","New chat")),
    ("layout",crate::language::tr("窗口布局与双屏","Window and display layout")),
] }

#[derive(Default)]
pub(super) struct Menu {
    key:u64,
    token:String,
    pub(super) filter:String,
    pub open:bool,
    entries:Vec<&'static str>,
    first:usize,
    selected:usize,
    wheel:ListWheel,
    pub(super) hover:Option<usize>,
    pub(super) more:bool,
    preserve:bool,
}

impl Menu {
    pub(super) fn set(&mut self,key:u64,token:&str,more:bool) {
        *self=Self { key,token:token.into(),more,..Default::default() };
        if more {
            self.entries=vec!["relay","draft","resume","preview","layout","model","usage",if workspace::redirect() { "queue" } else { "steer" },"help"];
        } else if let Some(q)=token.strip_prefix('/') {
            let q=q.to_ascii_lowercase();
            let q=match q.as_str() { "status"|"cost"=>"usage","models"=>"model","history"=>"resume","skill"=>"skills",_=>&q };
            for (name,title) in commands() {
                if name.starts_with(q) || title.contains(q) { self.entries.push(name); }
            }
            if self.entries.is_empty() && !q.contains(['/', '\\',':']) { self.filter=q.into(); self.entries.push("skills"); }
        } else if let Some(name)=token.strip_prefix('$') { self.filter=name.to_owned(); self.entries.push("skills"); }
        else if token.starts_with('@') { self.entries.push("attach"); }
        self.open=!self.entries.is_empty();
    }

    pub(super) fn extras(&mut self,key:u64,token:String) {
        *self=Self { key,token,open:true,preserve:true,entries:vec!["attach","skills"],..Default::default() };
    }

    fn first_row(&self,rows:usize)->usize {
        self.first.min(self.entries.len().saturating_sub(rows))
    }

    fn size(&self,w:f32,left:f32,bottom:f32)->(f32,f32,f32,usize) {
        let x=if self.more { (w-418.).max(8.) } else { (left+20.).min((w-348.).max(8.)) };
        let width=(w-x-14.).min(404.);
        let room=bottom-HEADER;
        let rows=(((room-19.)/34.) as usize).clamp(1,if self.more { 9 } else { 8 }).min(self.entries.len());
        let y=if self.more { HEADER+2. } else { bottom-rows as f32*34.-15. };
        (x,y,width,rows)
    }
}

impl App {
    pub(super) fn command_changed(&mut self) -> bool {
        let was=self.commands.open;
        self.commands.open=false;
        if self.chat.menu || self.chat.tasks.answering() { return was }
        let len=unsafe { GetWindowTextLengthW(self.draft.hwnd) };
        if !(1..=96).contains(&len) { return was }
        let text=self.draft.text();
        if text.contains(char::is_whitespace) || !text.starts_with(['/','$','@']) { return was }
        if text.starts_with('@') && text.len()>1 { return was }
        self.commands.set(self.chat.key,&text,false);
        was || self.commands.open
    }

    pub(super) fn commands_visible(&self)->bool {
        self.commands.open && self.commands.key==self.chat.key && !self.chat.menu && !self.chat.tasks.answering()
            && (self.commands.more || self.draft.text()==self.commands.token)
    }

    pub(super) fn input_left(&self,w:f32)->f32 {
        let left=self.reader.nav_width(w);
        if w-left<500. { 0. } else { left }
    }

    fn command_area(&self,w:f32,h:f32)->(f32,f32,f32,usize) {
        self.commands.size(w,self.input_left(w),h-FOOT-self.composer(h)-self.file_bar()-self.task_bar())
    }

    pub(super) fn draw_commands(&self,p:&Paint,w:f32,h:f32) {
        if !self.commands_visible() { return }
        let menu=&self.commands;
        let (x,y,width,rows)=self.command_area(w,h);
        let height=rows as f32*34.+12.;
        p.round(x,y,width,height,8.,PAL.edge);
        p.round(x+1.,y+1.,width-2.,height-2.,7.,PAL.popup);
        let first=menu.first_row(rows);
        for (i,&cmd) in menu.entries.iter().skip(first).take(rows).enumerate() {
            let (name,label)=if cmd=="draft" {
                (cmd,crate::language::tr("复制到草稿（不发送）","Copy to other draft without sending"))
            } else { commands().into_iter().find(|row|row.0==cmd).unwrap() };
            let top=y+6.+34.*i as f32;
            let active=i+first==menu.selected;
            let hot=menu.hover==Some(first+i);
            if active || hot { p.round(x+6.,top,width-12.,32.,5.,self.motion.menu_color(active,hot)); }
            let lead=if menu.more { 17. } else { 112. };
            if !menu.more { p.label(x+17.,top+6.,96.,&format!("/{name}"),&p.fonts.bold,if active || hot { PAL.text } else { PAL.link }); }
            let custom;
            let label=if !menu.filter.is_empty() {
                custom=format!("在技能中查找 {}",menu.filter);
                &custom
            } else { label };
            p.label(x+lead,top+6.,width-lead-36.,label,&p.fonts.small,if active || hot { PAL.text } else { PAL.muted });
            if hot || active && menu.hover.is_none() { p.label(x+width-34.,top+6.,24.,"›",&p.fonts.bold,PAL.text); }
        }
        if rows<menu.entries.len() {
            let unit=(height-12.)/menu.entries.len() as f32;
            p.fill(x+width-5.,y+6.+first as f32*unit,3.,rows as f32*unit,PAL.track);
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
        if !(l..l+width).contains(&x) || !(t..t+12.+rows as f32*34.).contains(&y) {
            self.commands.hover=None;
            if click { self.commands.open=false; }
            return click && self.commands.more && self.header_hit(w,x,y)==Some(tabs::Hit::More)
        }
        self.commands.hover=None;
        if y<t+6. { return true }
        let i=((y-t-6.)/34.) as usize;
        self.commands.first=self.commands.first_row(rows);
        if i<rows && self.commands.first+i<self.commands.entries.len() {
            self.commands.hover=Some(self.commands.first+i);
            if !click { self.motion.hover(self.hwnd,Some([l+6.,t+6.+34.*i as f32,width-12.,32.])); }
            if click { self.commands.selected=self.commands.first+i; self.command_key(13); }
        }
        true
    }

    pub(super) fn command_key(&mut self,vk:usize) {
        let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let rows=self.command_area(w,h).3;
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
        let Some(&name)=menu.entries.get(menu.selected) else { menu.open=false; return };
        let more=menu.more;
        menu.open=false;
        if !menu.more && !menu.preserve && menu.filter.is_empty() { self.draft.clear(); self.sync_draft_badge(); }
        self.info.clear();
        let hwnd=self.hwnd;
        let post=|msg,wp|unsafe { let _=PostMessageW(Some(hwnd),msg,WPARAM(wp),LPARAM(self.chat.key as isize)); };
        match name {
            "model"=>self.open_meter(hwnd,meter::Tab::Models,false),
            "usage"=>self.open_meter(hwnd,meter::Tab::Usage,true),
            "skills"=>post(SKILLS,1),
            "diff"=>post(CHANGES,0),
            "attach"=>post(ADD,0),
            "search"=>self.show_search(),
            "clear"|"new"=>{
                let agent=self.chat.agent();
                self.reset_saved();
                if name=="clear" { self.use_current_mode(); }
                self.add_agent(agent,self.sessions.mode);
            }
            "resume"=>self.browse(hwnd,None),
            "queue"|"steer"=>self.set_send_mode(name=="steer"),
            "relay"|"draft"=>{
                let (msg,arg)=if name=="relay" { (RELAY_MENU,0) } else { (COPY_DRAFT,self.chat.turn) };
                if unsafe { PostMessageW(Some(hwnd),msg,WPARAM(self.chat.key as usize),LPARAM(arg as isize)) }.is_err() {
                    self.info="操作未完成，请重试".into();
                }
            }
            "stop" if self.chat.busy || self.replay.is_some()=>self.submit(hwnd),
            "stop"=>self.info="当前没有运行中的任务".into(),
            "preview"=>self.switch(!self.chat.active),
            "join"=>workspace::join(hwnd),
            "layout"=>workspace::pick_layout(hwnd),
            "review"|"plan"=>{
                let tip=if name=="review" { "请检查当前工作区改动，按影响列出问题、证据和建议补测的场景。" }
                    else { "请先了解项目现状，列出具体实施步骤和验证方法，等我确认再修改。" };
                self.draft.select(0,0);
                self.draft.insert(&format!("{tip}\r\n"));
                self.draft.focus(false);
            }
            _=>{
                self.commands.set(self.chat.key,"/",true);
                self.commands.entries=commands().into_iter().map(|row|row.0).collect();
                self.commands.more=false;
                self.commands.preserve=true;
                self.commands.token=self.draft.text();
                self.draft.focus(false);
            }
        }
        if more { self.show_header_info(); }
    }

    pub(super) fn set_send_mode(&mut self,now:bool) {
        workspace::set_redirect(now);
        self.info=if now { "已切换为立即调整" } else { "已切换为排队发送" }.into();
    }
}

pub(super) fn composing(hwnd:HWND)->bool {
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
