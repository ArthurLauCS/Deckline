//! 单人和团队的切换。标题行的「单人 | 团队」一点就换，底栏的按钮只在团队里出现，用来换流程。对这条会话的下一轮生效，也作为以后新会话的默认值。
//! 团队会话自动分两栏，队友栏还没有队友时在这里选分工方式、看三家各自的职责、翻看以前的队友。
use super::*;
use crate::{language::tr,profile::{self,Flow}};

/// 流程按钮的宽度，再窄就收进 `/team`。
pub(super) fn width(w:f32)->f32 { if w>=900. { 124. } else if w>=340. { 62. } else { 0. } }

fn area(w:f32,h:f32)->[f32;4] {
    let [x,y,access,height]=toolbar::access_area(w,h);
    [x+access+6.,y,width(w),height]
}

impl App {
    pub(super) fn draw_team(&self,p:&Paint,w:f32,h:f32) {
        let [x,y,width,height]=self.team_area(w,h);
        let Some(f)=self.chat.flow.filter(|_|width>0. && !self.chat.relay.background()) else { return };
        let text=if width>=100. { format!("{} ▾",f.label()) } else { f.label().into() };
        p.button(x,y,width,height,false);
        p.round(x+1.,y+1.,width-2.,height-2.,4.,blend(PAL.panel,PAL.accent,0.18));
        p.paragraph(rect(x,y,width,height),&text,&p.fonts.action,PAL.link);
    }

    /// 底栏的流程按钮，只有团队会话才有。
    pub(super) fn team_area(&self,w:f32,h:f32)->[f32;4] {
        let [x,y,width,height]=area(w,h);
        if self.chat.flow.is_some() && !self.chat.temporary && !self.chat.relay.background() { [x,y,width,height] } else { [x-6.,y,0.,height] }
    }

    pub(super) fn set_flow(&mut self,flow:Option<Flow>) {
        workspace::remember_flow(flow);
        if self.chat.flow==flow { return }
        self.chat.flow=flow;
        // 正在答的这一轮不受影响，再点另一边就能撤回。
        self.info=if self.chat.busy {
            match flow {
                None=>tr("这轮答完后改成单人，点「团队」撤回","Solo after this turn. Click Team to undo").into(),
                Some(f)=>format!("{} · {}",tr("这轮答完后改成团队，点「单人」撤回","Team after this turn. Click Solo to undo"),f.label()),
            }
        } else { match flow {
            // CLI 会当场带着对话重开，不用等下一轮。
            None if self.cli_visible()=>tr("已切到单人，CLI 接着刚才的对话","Solo mode. The CLI continues this chat").into(),
            Some(_) if self.cli_visible()=>tr("已切到团队，直接在 CLI 里让它派给队友","Team mode. Ask the CLI to call its teammates").into(),
            None=>tr("已切到单人，下一轮起用原生方式","Solo mode from the next turn").into(),
            Some(f)=>format!("{} · {}",tr("已切到团队，下一轮起可以派给队友","Team mode from the next turn"),f.label()),
        } };
    }

    /// 队友栏现在没有露面的队友，整栏用来选分工方式。
    pub(super) fn board(&self)->bool { self.sessions.role==workspace::columns::Role::Member && !self.sessions.team.contains(&self.chat.key) }

    /// 队友栏空着时能点的行：分工方式，再往下是派出过的队友。
    fn board_rows(&self,w:f32,h:f32,mates:usize)->Vec<(Row,[f32;4])> {
        let row=board_row(self.fonts.metrics.body);
        let left=board_left(w);
        let width=(w-2.*left).min(620.);
        let mut y=self.header_height()+100.;
        let mut rows=Vec::new();
        for f in Flow::ALL { rows.push((Row::Flow(f),[left-12.,y,width+24.,row])); y+=row; }
        y+=50.;
        for i in 0..3 { rows.push((Row::Duty(i),[left-12.,y,width+24.,row])); y+=row; }
        y+=50.;
        for i in 0..mates { rows.push((Row::Mate(i),[left-12.,y,width+24.,row])); y+=row; }
        rows.retain(|r|r.1[1]+row<=h-8.);
        rows
    }

    pub(super) fn draw_board(&self,p:&Paint,w:f32,h:f32) {
        let Some((flow,agent,busy,mates))=workspace::other_pane(self.hwnd,|a|(a.chat.flow,a.chat.agent(),a.chat.busy,a.chat.relay.roster())) else { return };
        let f=p.fonts;
        let left=board_left(w);
        let width=(w-2.*left).min(620.);
        let top=self.header_height()+20.;
        p.line(left,top,width,tr("怎么分工","How to split the work"),&f.single_bold,PAL.text);
        p.line(left,top+26.,width,&if busy { tr("{} 正在处理，派出队友后会出现在这一栏。","{} is working. Teammates it calls appear here.").replace("{}",agent) } else if crate::language::is_en() { format!("Send the task to {agent}. Teammates it calls appear in this column.") } else { format!("任务照常发给 {agent}，它派出去的队友会出现在这一栏。") },&f.single,PAL.muted);
        let rows=self.board_rows(w,h,mates.len());
        let roles=crate::roles::load();
        let skills=workspace::center::counts(self.hwnd,&self.directory);
        let head=|x:f32,y:f32,width:f32,text:&str|{
            p.fill(x+12.,y-30.,width-24.,1.,PAL.line);
            p.line(x+12.,y-24.,width-24.,text,&f.single,PAL.muted);
        };
        let name=if crate::language::is_en() { 92. } else { 84. };
        for (row,[x,y,width,height]) in rows {
            let line=y+(height-(f.metrics.body*1.55).ceil().max(23.))*0.5;
            match row {
                Row::Flow(v)=>{
                    let on=flow==Some(v);
                    if on { p.round(x,y,width,height,4.,PAL.surface); p.round(x,y+7.,3.,height-14.,1.5,PAL.accent); }
                    p.line(x+12.,line,name,v.label(),if on { &f.single_bold } else { &f.single_body },if on { PAL.text } else { PAL.muted });
                    p.line(x+22.+name,line,width-name-34.,v.about(),&f.single,if on { PAL.text } else { PAL.muted });
                }
                Row::Duty(i)=>{
                    if i==0 { head(x,y,width,tr("各自干什么","Who does what")); }
                    let a=crate::style::Agent::ALL[i];
                    p.round(x+12.,y+height*0.5-3.5,7.,7.,3.5,a.tone());
                    p.line(x+26.,line,name-4.,a.name(),&f.single_body,PAL.text);
                    let edge=skill_edge(f);
                    if let Some(n)=skills { p.line(x+width-edge+6.,line,edge-12.,&if crate::language::is_en() { format!("{} skills ›",n[i]) } else { format!("{} 个技能 ›",n[i]) },&f.single,PAL.link); }
                    let about=roles[i].line();
                    let about=match (a.name()==agent,about.is_empty()) { (true,true)=>tr("队长","Lead").into(),(true,false)=>format!("{} · {about}",tr("队长","Lead")),(false,true)=>tr("由队长按任务安排","The lead decides").into(),_=>about };
                    p.line(x+22.+name,line,(width-name-edge-26.).max(0.),&about,&f.single,PAL.muted);
                }
                Row::Mate(i)=>{
                    let m=&mates[i];
                    if i==0 { head(x,y,width,tr("派出过的队友","Earlier teammates")); }
                    let state=mono_width(m.state.0,f.metrics.project).ceil()+4.;
                    p.line(x+12.,line,name+10.,&m.name,&f.single_body,PAL.text);
                    p.line(x+22.+name,line,(width-name-state-46.).max(0.),&m.task,&f.single,PAL.muted);
                    p.line(x+width-state-12.,line,state,m.state.0,&f.single,m.state.1);
                }
            }
        }
    }

    /// 单人会话里点名让另一家 AI 做事时，提醒可以切到团队。消息照常发给当前 AI。
    pub(super) fn suggest_team(&mut self,text:&str) {
        if self.chat.flow.is_none() && !self.chat.temporary && crate::dispatch::named(text)!=0 {
            self.info=tr("单人会话不会派给其他 AI，点标题行的「团队」就能派","Solo chats do not delegate. Click Team in the header to switch.").into();
            self.show_header_info();
        }
    }
}

#[derive(Clone,Copy,Debug,PartialEq)]
enum Row { Flow(Flow), Duty(usize), Mate(usize) }

/// 「各自干什么」那几行右边留给技能数的宽度，点它看这一家的技能，点别处改职责。
fn skill_edge(f:&Fonts)->f32 { mono_width(if crate::language::is_en() { "000 skills ›" } else { "000 个技能 ›" },f.metrics.project).ceil()+12. }

fn board_row(body:f32)->f32 { ((body*1.55).ceil()+9.).max(32.) }
fn board_left(w:f32)->f32 { (w*0.06).clamp(20.,64.) }

/// 队友栏空着时的鼠标和键盘。标题行照常，其余地方只有这几行能点，打字直接进主对话的输入框。
pub(super) fn board_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->Option<LRESULT> {
    if !matches!(msg,WM_MOUSEMOVE|WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_LBUTTONUP|WM_RBUTTONDOWN|WM_RBUTTONUP|WM_MBUTTONDOWN|WM_MBUTTONUP|WM_MOUSEWHEEL|WM_CHAR|WM_KEYDOWN) { return None }
    if with_app(hwnd,|a|a.board())!=Some(true) { return None }
    let mates=other_pane(hwnd,|a|a.chat.relay.roster()).unwrap_or_default();
    let (hit,area)=with_app(hwnd,|a|{
        let (x,y)=(lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale);
        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        if y<a.header_height() { return (None,a.header_hit(w,x,y).map(|hit|a.header_layout(w).area(hit))) }
        a.board_rows(w,h,mates.len()).into_iter().find(|r|tabs::inside(r.1,x,y)).map_or((None,None),|(row,area)|(Some(row),Some(area)))
    })?;
    match msg {
        WM_MOUSEMOVE=>{ if with_app(hwnd,|a|a.motion.hover(hwnd,area))==Some(true) { unsafe { let _=InvalidateRect(Some(hwnd),None,false); } } }
        WM_LBUTTONDOWN=>{
            unsafe { let _=SetFocus(Some(hwnd)); }
            let main=workspace::columns::home(hwnd);
            match hit {
                Some(Row::Flow(f))=>{ with_app(main,|a|a.set_flow(Some(f))); workspace::notify(); }
                Some(Row::Duty(i))=>{
                    let skills=with_app(hwnd,|a|area.is_some_and(|r|lp.0 as i16 as f32/a.scale>=r[0]+r[2]-skill_edge(&a.fonts)))==Some(true);
                    let _=if skills { workspace::center::open_skills(i) } else { workspace::center::open(workspace::center::Tab::Roles) };
                }
                Some(Row::Mate(i))=>if let Some(key)=with_app(main,|a|a.chat.key) { workspace::relay::visit_history(main,key,mates[i].index,mates[i].peer); },
                None=>{ if area.is_some() { workspace::panes::click(hwnd,lp); } }
            }
            unsafe { for h in [hwnd,main] { let _=InvalidateRect(Some(h),None,false); } }
        }
        WM_CHAR if wp.0>=32=>{
            let main=workspace::columns::home(hwnd);
            if let Some(draft)=with_app(main,|a|{ a.focus_input(); if a.cli_visible() { a.hwnd } else { a.draft.hwnd } }) { unsafe { let _=PostMessageW(Some(draft),WM_CHAR,wp,lp); } }
        }
        WM_KEYDOWN=>return None,
        _=>{}
    }
    Some(LRESULT(0))
}

/// 三家本机已装的技能名，用来勾选哪些只在团队里出现。
pub(super) fn skill_names()->Vec<String> {
    let home=std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let mut names=workspace::team_skills();
    for dir in [".claude/skills",".codex/skills",".agents/skills",".gemini/skills"] {
        names.extend(std::fs::read_dir(home.join(dir)).into_iter().flatten().flatten().filter(|e|e.path().join("SKILL.md").is_file())
            .filter_map(|e|profile::skill_name(&e.file_name().to_string_lossy())));
    }
    names.sort();
    names.dedup();
    names
}

pub(super) fn edit_rules()->String {
    match profile::rules_file() { Ok(path)=>links::open_file(&path,None).into(),Err(e)=>format!("{} · {e}",tr("无法打开分工约定","Cannot open the team rules")) }
}

#[test]
fn the_team_button_never_overlaps_its_neighbours() {
    for w in [300.,340.,360.,380.,420.,520.,640.,760.,900.,1100.,1600.] {
        let [x,_,width,_]=area(w,800.);
        assert!(meter::model_end(w)<=x+0.5 || width==0.,"{w}: 模型 {} 按钮 {x}",meter::model_end(w));
        // 一栏最窄拖到 340，按钮还在。再窄的只有示例窗，按钮收起。
        assert_eq!(width==0.,w<340.);
        assert!(width==0. || x+width<=w-meter::usage_width(w)-6.,"{w}");
    }
}

#[test]
fn the_header_switches_fit_at_every_width_and_teammates_have_none() {
    use tabs::Hit::*;
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    for role in [workspace::columns::Role::Plain,workspace::columns::Role::Main] {
        a.sessions.role=role;
        for w in [300.,340.,380.,446.,520.,620.,700.,960.,1400.] {
            a.place_header(w,96).unwrap();
            let l=a.header_layout(w);
            let mut spans=vec![l.area(View),l.area(Solo),l.area(Team),l.area(Search),l.area(More)];
            if l.seat[1]>0. { spans.push(l.area(Swap)); }
            spans.sort_by(|a,b|a[0].total_cmp(&b[0]));
            assert!(spans.windows(2).all(|s|s[0][0]+s[0][2]<=s[1][0]+0.5) && spans.iter().all(|s|s[0]>=0. && s[0]+s[2]<=w),"{w} {role:?} {spans:?}");
            for hit in [View,Solo,Team] { let [x,y,width,height]=l.area(hit); assert_eq!(a.header_hit(w,x+width/2.,y+height/2.),Some(hit),"{w}"); }
        }
    }
    a.sessions.role=workspace::columns::Role::Member;
    assert_eq!(a.header_layout(700.).mode[1],0.);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn choosing_a_mode_changes_this_chat_and_later_chats_only() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.set_flow(None);
    assert!(a.chat.profile().guide.is_empty() && !a.chat.profile().team);
    a.suggest_team("让 Codex 复核一下");
    assert!(a.info.contains("单人") || a.info.contains("Solo"));
    assert_eq!(a.team_area(1000.,800.)[2],0.,"单人会话的底栏没有流程按钮");
    a.set_flow(Some(Flow::Review));
    assert!(a.team_area(1000.,800.)[2]>0.);
    assert!(a.chat.profile().team && a.chat.profile().hide.is_empty() && a.chat.profile().guide.contains("独立复核"));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
