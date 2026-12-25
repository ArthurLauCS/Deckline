//! 「开始使用」：三家客户端装没装、登没登录，人手不齐时怎么协作，技能和钩子齐不齐。缺什么当场点一下就补上。
use super::*;
use super::settings::{Sheet,button,choice};
use crate::{kit::{Help,Piece,State},language::tr,members::{self,Trouble}};
use sidebar::{last_flow,settings::Setting};
use std::{os::windows::process::CommandExt,process::Command};

const GUIDES:[&str;3]=["https://learn.chatgpt.com/docs/codex/cli","https://code.claude.com/docs/en/setup","https://antigravity.google/docs/install/?tab=cli"];

pub(super) fn guide(agent:usize)->String { if crate::sys::open(Path::new(GUIDES[agent])) { String::new() } else { format!("{} {}",tr("打不开浏览器，地址是","Could not open the browser:"),GUIDES[agent]) } }

/// 在单独的命令窗口里登录，用客户端自己的登录流程。工作台不经手账号和密码。
pub(super) fn login(agent:usize)->String {
    let failed=||tr("打不开登录窗口","Could not open the sign-in window").to_owned();
    let (exe,args)=match agent { 0=>(crate::codex::executable(),"login"),1=>(crate::claude_exe::find(),"auth login"),_=>(crate::gemini::acp::executable(),"") };
    let Some(exe)=exe else { return failed() };
    let mut cmd=Command::new("cmd");
    if crate::guard::plain(&mut cmd).is_err() { return failed() }
    crate::dispatch::detach(&mut cmd);
    cmd.raw_arg(format!("/d /k \"\"{}\" {args}\"",exe.display())).creation_flags(0x10);
    match cmd.spawn() { Ok(_)=>tr("登录完回来点右上角的刷新","When done, click refresh at the top right").into(),Err(_)=>failed() }
}

/// 把说明写进正在用的那条会话的输入框，不发送。
pub(super) fn ask(help:Help)->String {
    let Some(hwnd)=target() else { return String::new() };
    let text=help.text();
    let done=with_app(hwnd,|a|if a.cli_visible() { a.type_into_cli(&text) } else { a.append_main_draft(&text); true });
    if done!=Some(true) { return tr("现在放不进输入框，等这一轮答完再试","The input is busy. Try again after this turn").into() }
    unsafe { let _=SetForegroundWindow(screens::frame()); }
    with_app(hwnd,|a|a.focus_input());
    tr("已写进输入框，看过再发","Added to the input. Review it, then send").into()
}

/// 按平时用的流程开一条团队会话。
pub(super) fn team_chat()->String {
    let Some(hwnd)=target() else { return String::new() };
    let troubles=members::troubles();
    with_app(hwnd,|a|{
        // 现在这条用的那一家能用就接着用它当队长，不然换一家能用的。
        let now=a.chat.agent();
        let able=|i:usize|troubles[i].is_none();
        let known=|i:usize|able(i) && !sidebar::signed_out(i);
        let lead=crate::roles::AGENTS.iter().position(|n|*n==now).filter(|&i|able(i)).or_else(||[1,0,2].into_iter().find(|&i|known(i))).or_else(||[1,0,2].into_iter().find(|&i|able(i)));
        let Some(lead)=lead else { return tr("三家都用不了，先登录一家","None is available. Sign in to one first").to_owned() };
        let mode=match sidebar::new_permission() { Permission::Read=>sessions::Mode::Saved,Permission::Review=>sessions::Mode::Confirm,Permission::Full=>sessions::Mode::Full };
        // 新会话一打开就是团队，CLI 不用开了再重开；平时默认用什么不跟着变。
        let usual=sidebar::flow();
        let flow=Some(usual.unwrap_or_else(last_flow));
        remember_flow(flow);
        let made=a.add_agent(crate::roles::AGENTS[lead],mode);
        // 只有一条空会话时是接着用它，不是新开的。
        if made && a.chat.flow!=flow { a.set_flow(flow); }
        remember_flow(usual);
        if made { String::new() } else { tr("现在开不了新会话，等正在打开的那条加载完再试","Cannot open a chat now. Try again once the current one has loaded").into() }
    }).unwrap_or_default()
}

impl Page {
    pub(super) fn draw_start(&self,s:&mut Sheet) {
        let troubles=self.crew;
        s.group(tr("客户端","Clients"));
        for a in crate::style::Agent::ALL {
            let i=a as usize;
            let signed_out=self.out[i];
            let (note,ink,mut buttons)=match troubles[i] {
                Some(Trouble::Missing)=>(Trouble::Missing.label(),PAL.gold,vec![button(tr("安装说明","How to install"),Act::Guide(i))]),
                Some(Trouble::Login)=>(Trouble::Login.label(),PAL.gold,vec![button(tr("登录","Sign in"),Act::Login(i))]),
                Some(t)=>(t.label(),if t==Trouble::Paused { PAL.muted } else { PAL.gold },vec![]),
                None if signed_out=>(tr("没查到登录","No sign-in found").into(),PAL.gold,vec![button(tr("登录","Sign in"),Act::Login(i))]),
                None=>{
                    let left=&self.left[i];
                    (if left.contains('%') { format!("{} {left}",tr("能用 · 剩余","Ready · left")) } else { left.clone() },PAL.text,vec![])
                }
            };
            if troubles[i]!=Some(Trouble::Missing) {
                let paused=troubles[i]==Some(Trouble::Paused);
                buttons.push(button(if paused { tr("恢复","Resume") } else { tr("暂停","Pause") },Act::Join(i,paused)));
            }
            s.item(Some(a.tone()),a.name(),&note,ink,None,buttons);
        }
        s.row(tr("新项目先开","New projects"),starters());

        s.group(tr("协作","Teamwork"));
        let flow=sidebar::flow();
        // 查不到登录不等于没登录，只提醒，不拦着派。
        let unsure=(0..3).filter(|&i|troubles[i].is_none() && self.out[i]).map(|i|crate::roles::AGENTS[i]).collect::<Vec<_>>().join(tr("、"," and "));
        let lineup=if unsure.is_empty() { self.lineup.clone() } else { format!("{}{}{unsure}{}",self.lineup,tr("，但没查到 ",", but no sign-in found for "),tr(" 的登录","")) };
        s.item(None,tr("人手","Who is in"),&lineup,if !unsure.is_empty() || troubles.iter().any(Option::is_some) { PAL.gold } else { PAL.text },None,vec![button(tr("开一条团队会话","New team chat"),Act::TeamChat)]);
        s.row(tr("新会话","New chats"),flows(flow));

        s.group(tr("技能","Skills"));
        let absent=Piece::skills().filter(|&p|self.state(p)==State::Absent).count();
        let names=Piece::skills().map(Piece::name).collect::<Vec<_>>().join(tr("、",", "));
        s.item(None,tr("团队入门","Starter set"),&names,if absent>0 { PAL.muted } else { PAL.text },None,if absent>0 { vec![button(tr("放进来","Add"),Act::Starter)] } else { vec![button(tr("查看","View"),Act::Filter(Filter::Team))] });
        let n=self.apart.len();
        let (note,buttons)=if !self.loaded { (tr("正在读取技能…","Reading skills…").into(),vec![]) }
            else if n==0 { (tr("你放的技能都共用给三家了","All your skills are shared with all three").into(),vec![]) }
            else {
                let armed=self.armed==Some(Act::ShareAll);
                (crate::language::many(n,"{} 个技能还没共用给三家","{} skill is not shared with all three","{} skills are not shared with all three").replace("{}",&n.to_string()),vec![button(if armed { tr("确认，全部共用","Confirm") } else { tr("全部共用","Share all") },Act::ShareAll)])
            };
        s.item(None,tr("三家共用","Shared"),&note,PAL.text,None,buttons);

        s.group(tr("钩子","Hooks"));
        let broken=self.hooks.iter().filter(|h|h.health.broken()).count();
        let mut note=crate::style::Agent::ALL.map(|a|format!("{} {}",a.name(),self.hooks.iter().filter(|h|h.agent==a as usize).count())).join(" · ");
        if broken>0 { note=format!("{} · {note}",tr("{} 个跑不起来","{} cannot run").replace("{}",&broken.to_string())); }
        s.item(None,tr("已配好的","Configured"),&note,if broken>0 { PAL.gold } else { PAL.text },None,vec![button(tr("查看","View"),Act::Tab(Tab::Hooks))]);

        s.group(tr("让 AI 帮忙","Ask an AI"));
        s.buttons([Help::Skill,Help::Hook,Help::Flow].map(|h|button(h.label(),Act::Ask(h))).into());
    }
}

/// 新项目先开哪几家，可以多选。选了不止一家时标出先后，1 在最前面。
pub(super) fn starters()->Vec<super::settings::Choice> {
    let now=sidebar::starters();
    sidebar::STARTERS.into_iter().map(|a|{
        let at=now.iter().position(|v|*v==a);
        choice(match at { Some(i) if now.len()>1=>format!("{} {a}",i+1),_=>a.into() },at.is_some(),Setting::Starter(a))
    }).collect()
}

/// 单人和六种流程，选中的是新会话默认用的那个。
pub(super) fn flows(now:Option<Flow>)->Vec<super::settings::Choice> {
    std::iter::once(None).chain(Flow::ALL.map(Some)).map(|f|choice(f.map_or(tr("单人","Solo"),Flow::label),f==now,Setting::Flow(f))).collect()
}
