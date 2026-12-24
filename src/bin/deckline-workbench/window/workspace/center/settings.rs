//! 设置页里的「外观」「窗口」「通用」「关于」。左列是名称，右列是可选的值，点了马上生效。
use super::*;
use super::view::{Pen,PAD,HEAD};
use sidebar::{settings::{Setting,builds,saved},shelf::Reminders};

/// 名称列的宽度；窄到放不下两列时，名称放在选项上面一行。
const LABEL:f32=128.;
const STACK:f32=560.;
/// 一行选项占的高度，按钮本身高 26。
const LINE:f32=32.;

/// 一行：名称、可选的值和现在选中的是不是它。
struct Choice { text:String,on:bool,act:Act,sketch:Option<usize>,danger:bool }

fn choice(text:impl Into<String>,on:bool,setting:Setting)->Choice { Choice { text:text.into(),on,act:Act::Set(setting),sketch:None,danger:false } }
fn switch(on:bool,setting:fn(bool)->Setting)->Vec<Choice> { vec![choice(tr("开","On"),on,setting(true)),choice(tr("关","Off"),!on,setting(false))] }

/// 从开头省略，保住能认出目录的尾部。
fn keep_tail(text:&str,fits:impl Fn(&str)->bool)->String {
    if fits(text) { return text.into() }
    let chars=text.chars().collect::<Vec<_>>();
    let clip=|n:usize|format!("…{}",chars[chars.len()-n..].iter().collect::<String>());
    let (mut low,mut high)=(0,chars.len());
    while low<high {
        let n=(low+high).div_ceil(2);
        if fits(&clip(n)) { low=n; } else { high=n-1; }
    }
    clip(low)
}

/// 正在往下排的一页。
struct Sheet<'a,'b> { pen:&'a mut Pen<'b>,left:f32,right:f32,y:f32,stacked:bool,groups:usize }

impl Sheet<'_,'_> {
    /// 一组设置的小标题。
    fn group(&mut self,text:&str) {
        if self.groups>0 { self.y+=14.; }
        self.groups+=1;
        self.pen.p.line(PAD,self.y,self.right-PAD,text,&self.pen.p.fonts.single_bold,PAL.text);
        self.y+=LINE;
    }

    /// 写名称，返回右边内容从哪里开始。
    fn name(&mut self,text:&str)->f32 {
        self.pen.p.line(PAD,self.y+1.5,if self.stacked { self.right-PAD } else { LABEL-8. },text,&self.pen.p.fonts.single,PAL.muted);
        if self.stacked { self.y+=26.; }
        self.left
    }

    fn row(&mut self,name:&str,choices:Vec<Choice>) {
        let left=self.name(name);
        let mut x=left;
        for c in choices {
            let icon=if c.sketch.is_some() { 36. } else { 0. };
            let wide=self.pen.wide(&c.text,&self.pen.p.fonts.action)+18.+icon;
            if x+wide>self.right && x>left { x=left; self.y+=LINE; }
            self.pen.option(x,self.y,wide,icon,&c.text,c.on,c.danger,c.act);
            if let Some(i)=c.sketch { screens::sketch(&self.pen.p,i,x+9.,self.y+4.,if c.on { PAL.accent } else { PAL.muted },if c.on { PAL.accent_soft } else { PAL.surface }); }
            x+=wide+6.;
        }
        self.y+=LINE+4.;
    }

    fn fact(&mut self,name:&str,value:&str) {
        let left=self.name(name);
        self.pen.p.line(left,self.y+1.5,self.right-left,value,&self.pen.p.fonts.single,PAL.text);
        self.y+=if self.stacked { 34. } else { 26. };
    }
}

impl Page {
    pub(super) fn draw_settings(&self,pen:&mut Pen,w:f32,h:f32) {
        let area=[0.,HEAD,w,h-HEAD];
        let top=self.top[4];
        let mut end=0.;
        pen.clip(area,|pen|{
            let stacked=w<STACK;
            let mut s=Sheet { pen,left:if stacked { PAD } else { PAD+LABEL },right:w-PAD,y:HEAD+18.-top,stacked,groups:0 };
            match self.tab {
                Tab::Look=>look(&mut s),
                Tab::Layout=>layout(&mut s),
                Tab::General=>self.general(&mut s),
                _=>self.about(&mut s),
            }
            end=s.y+top-HEAD+12.;
        });
        pen.bar(4,area,end,top);
    }

    fn general(&self,s:&mut Sheet) {
        let now=saved();
        s.group(tr("会话","Chats"));
        s.row(tr("AI 忙时发消息","Message while busy"),vec![choice(tr("立即调整","Steer now"),now.redirect,Setting::Steer(true)),choice(tr("排队","Queue"),!now.redirect,Setting::Steer(false))]);
        s.row(tr("自动归档","Auto-archive"),restore::catalog::PERIODS.into_iter().map(|d|{
            let text=match d { 0=>tr("关","Off").to_owned(),1 if crate::language::is_en()=>"1 day idle".into(),_=>tr("{} 天没动","{} days idle").replace("{}",&d.to_string()) };
            choice(text,now.archive==d,Setting::Archive(d))
        }).collect());
        s.group(tr("提醒","Alerts"));
        s.row(tr("哪些要提醒","Alert me about"),[(tr("全部","Everything"),Reminders::All),(tr("仅重要","Important only"),Reminders::Important),(tr("静默","Nothing"),Reminders::Mute)].into_iter().map(|(t,m)|choice(t,now.reminders==m,Setting::Remind(m))).collect());
        s.row(tr("提示音","Sound"),switch(!now.silent,Setting::Sound));
        s.group(tr("打开文件","Opening files"));
        // 选过的编辑器卸载了，就用找到的第一个，和实际打开时一致。
        let used=if self.editors.contains(&now.editor) { now.editor } else { self.editors.first().copied().unwrap_or(now.editor) };
        s.row(tr("默认编辑器","Default editor"),self.editors.iter().map(|&e|choice(e.label(),e==used,Setting::Editor(e))).collect());
        s.row(tr("按文件类型","By file type"),vec![choice(tr("设置…","Set up…"),false,Setting::OpenWith)]);
        s.group(tr("项目目录","Project folders"));
        let left=s.name(tr("扫描这些目录","Scanned folders"));
        let fonts=s.pen.p.fonts;
        for dir in &now.roots {
            let act=Act::Set(Setting::Forget(dir.clone()));
            let armed=self.armed.as_ref()==Some(&act);
            let text=if armed { tr("确认移除","Remove it") } else { tr("移除","Remove") };
            let wide=fonts.width(text,&fonts.single);
            let room=s.right-left-wide-20.;
            s.pen.p.line(left,s.y+1.5,room,&keep_tail(&dir.display().to_string(),|t|fonts.width(t,&fonts.single)<=room-2.),&fonts.single,PAL.text);
            s.pen.p.line(s.right-wide,s.y+1.5,wide+2.,text,&fonts.single,if armed { PAL.neg } else { PAL.link });
            s.pen.hit([s.right-wide-6.,s.y,wide+6.,26.],act);
            s.y+=LINE;
        }
        let mut x=left;
        for (text,setting) in [(tr("添加目录…","Add folder…"),Setting::AddRoot),(tr("重新扫描","Scan again"),Setting::Rescan),(tr("复制当前路径","Copy current path"),Setting::CopyPath)] {
            let wide=s.pen.wide(text,&fonts.action)+18.;
            if x+wide>s.right && x>left { x=left; s.y+=LINE; }
            x+=s.pen.chip(x,s.y,text,None,false,Act::Set(setting))+6.;
        }
        s.y+=LINE+8.;
    }

    fn about(&self,s:&mut Sheet) {
        s.fact(tr("版本","Version"),env!("CARGO_PKG_VERSION"));
        for line in builds() {
            let (name,value)=line.split_once(" · ").unwrap_or((tr("状态","Status"),line.as_str()));
            s.fact(name,value);
        }
        s.y+=12.;
        s.row(tr("反馈问题","Report a problem"),vec![choice(tr("复制诊断摘要","Copy diagnostics"),false,Setting::Diagnostics)]);
        let quit=Act::Set(Setting::Quit);
        let text=if self.armed.as_ref()==Some(&quit) { tr("确认退出，停止全部任务","Quit and stop all tasks") } else { tr("彻底退出","Quit completely") };
        s.row(tr("后台任务","Background tasks"),vec![Choice { danger:true,..choice(text,false,Setting::Quit) }]);
    }
}

fn look(s:&mut Sheet) {
    let now=saved();
    let large=SIZE.get().body>METRICS.body;
    let prose=crate::style::PROSE.get();
    let english=crate::language::is_en();
    s.row(tr("主题","Theme"),[(tr("暖炭橙黑","Warm charcoal"),Theme::Warm),(tr("深墨青蓝","Midnight teal"),Theme::Ink),(tr("暖纸浅色","Warm paper"),Theme::Paper)].into_iter().map(|(t,v)|choice(t,!now.system && PAL.theme()==v,Setting::Theme(v)))
        .chain([choice(tr("跟随系统","System"),now.system,Setting::System)]).collect());
    s.row(tr("字号","Text size"),vec![choice(tr("标准","Standard"),!large,Setting::Large(false)),choice(tr("偏大","Large"),large,Setting::Large(true))]);
    s.row(tr("正文字体","Body font"),vec![choice(tr("阅读字体","Reading"),prose,Setting::Prose(true)),choice(tr("等宽","Monospace"),!prose,Setting::Prose(false))]);
    s.row(tr("动效","Motion"),switch(!now.still,Setting::Motion));
    s.row("语言 / Language",vec![choice("中文",!english,Setting::English(false)),choice("English",english,Setting::English(true))]);
}

fn layout(s:&mut Sheet) {
    let right=columns::main_right();
    // 团队会话会临时分成两栏，这里显示的是平时选的那种。
    let now=match screens::layout() { 0|1=>!screens::prefers_single() as usize,n=>n };
    s.row(tr("布局","Layout"),screens::layouts().into_iter().enumerate().map(|(i,t)|Choice { sketch:Some(i),..choice(t,i==now,Setting::Layout(i)) }).collect());
    s.row(tr("主对话位置","Main chat side"),vec![choice(tr("左","Left"),!right,Setting::MainRight(false)),choice(tr("右","Right"),right,Setting::MainRight(true))]);
    if screens::mode()==screens::Mode::Overview {
        s.row(tr("两窗一起移动","Move together"),switch(screens::dock::locked(),Setting::Lock));
        let single=screens::prefers_single();
        s.row(tr("主屏会话","Main screen"),vec![choice(tr("一栏","One column"),single,Setting::Single(true)),choice(tr("两栏","Two columns"),!single,Setting::Single(false))]);
    }
    s.row(tr("各栏宽度","Column widths"),vec![choice(tr("还原默认","Reset"),false,Setting::ResetSizes)]);
}

#[test]
fn long_paths_keep_their_tail() {
    let fonts=Fonts::from_metrics(Metrics::for_size(true)).unwrap();
    let path=format!("C:\\{}\\deckline-project",["very-long-folder-name";12].join("\\"));
    let head=keep_tail(&path,|t|fonts.width(t,&fonts.single)<=212.);
    assert!(head.starts_with('…') && head.ends_with("deckline-project") && fonts.width(&head,&fonts.single)<=212.,"{head}");
    assert_eq!(keep_tail("C:\\a",|_|true),"C:\\a");
    assert_eq!(keep_tail("abcdef",|s|s.chars().count()<=4),"…def");
}
